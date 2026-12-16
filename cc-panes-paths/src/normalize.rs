//! 同宿主路径归一化：verbatim 前缀、分隔符、尾分隔符、盘符大小写。
//!
//! 背景见 `docs/35-unc-path-contamination.md`：`Path::canonicalize()` 在 Windows 上
//! 必然产出 `\\?\C:\...` 形式，而 `cmd.exe` 拒绝以它作为 cwd（"UNC paths are not
//! supported. Defaulting to Windows directory."），会把 CLI 启到 `C:\Windows`。
//!
//! 去前缀统一走 [`dunce`]：它只对「能安全降级成普通路径」的 verbatim 路径剥前缀，
//! 对 `\\?\UNC\server\share`、超长路径等**保持原样**——手写的
//! `strip_prefix(r"\\?\")` 在这些情况下会产出坏路径。
//! 非 Windows 平台上 `dunce` 的实现即恒等函数。
//!
//! 本模块**不**做 `/mnt/d`、`D:\`、WSL UNC 之间的跨形式映射：那是项目身份
//! （[`crate::identity_key`]）或 WSL 视角比较（[`crate::wsl_compare_key`]）的事。

use std::path::{Path, PathBuf};

/// 剥离可安全剥离的 `\\?\` 前缀，返回 `PathBuf`。
pub fn simplify_path(path: impl AsRef<Path>) -> PathBuf {
    dunce::simplified(path.as_ref()).to_path_buf()
}

/// 字符串版本：用于已经是 `String`/`&str` 的路径（DB 列、IPC 载荷等）。
pub fn simplify_path_str(path: &str) -> String {
    dunce::simplified(Path::new(path))
        .to_string_lossy()
        .to_string()
}

/// `Option` 版本：`None` 原样透传，便于在 SQL 参数绑定处直接套用。
pub fn simplify_opt_path_str(path: Option<&str>) -> Option<String> {
    path.map(simplify_path_str)
}

/// 归一化同一宿主上的项目路径，同时保留原路径所用的分隔符风格。
///
/// Windows 盘符路径会剥离安全的 verbatim 前缀、统一为大写盘符并去掉非根路径的
/// 尾分隔符。普通 UNC、WSL Linux 路径和 Unix 路径不会做大小写折叠。
pub fn normalize_project_path(path: impl AsRef<Path>) -> PathBuf {
    let simplified = simplify_path(path);
    let mut value = strip_verbatim_disk_prefix(&simplified.to_string_lossy()).to_string();

    if is_drive_path(&value) {
        value.replace_range(0..1, &value[..1].to_ascii_uppercase());
    }
    trim_trailing_separators(&mut value);

    PathBuf::from(value)
}

/// 同宿主比较的基础形式：剥安全的 verbatim 前缀、`\` 统一为 `/`、去掉非根尾分隔符。
///
/// 不做大小写折叠；需要直接拿来比较或做前缀判断时用 [`comparison_key`]。
pub fn comparison_path(path: impl AsRef<Path>) -> String {
    let simplified = simplify_path(path);
    let mut value = strip_verbatim_disk_prefix(&simplified.to_string_lossy()).replace('\\', "/");
    trim_trailing_separators(&mut value);
    value
}

/// 同宿主比较键：[`comparison_path`] 之上，只对 Windows 语义的部分忽略 ASCII 大小写。
///
/// 盘符路径整体小写；`//wsl.localhost/<distro>/mnt/<drive>/...` 只小写 `<drive>/...`
/// 部分（distro 名与主机前缀保持原样）。普通 UNC、WSL Linux 路径、Unix 路径大小写敏感。
pub fn comparison_key(path: impl AsRef<Path>) -> String {
    let value = comparison_path(path);
    if is_drive_path(&value) {
        return value.to_ascii_lowercase();
    }
    if let Some((prefix, windows)) = wsl_mounted_drive_parts(&value) {
        return format!("{prefix}{}", windows.to_ascii_lowercase());
    }
    value
}

/// 判断两个项目路径在同一宿主上是否等价（= [`comparison_key`] 相等）。
///
/// 仅盘符路径和同一 WSL distro 下的 `/mnt/<drive>` 部分按 Windows 语义忽略
/// ASCII 大小写。普通 UNC 与 WSL Linux 文件系统路径保持大小写敏感；这里也不做
/// `/mnt/d`、`D:\\`、WSL UNC 之间的跨形式身份映射。
pub fn paths_equivalent(a: impl AsRef<Path>, b: impl AsRef<Path>) -> bool {
    comparison_key(a) == comparison_key(b)
}

/// 按路径组件判断 `path` 是否等于 `prefix` 或位于其下（比较口径同 [`comparison_key`]）。
///
/// `D:\repo-other` 不算在 `D:\repo` 之下。
pub fn path_starts_with(path: impl AsRef<Path>, prefix: impl AsRef<Path>) -> bool {
    let path = comparison_key(path);
    let prefix = comparison_key(prefix);
    if path == prefix {
        return true;
    }
    if prefix.is_empty() {
        return false;
    }
    if prefix.ends_with('/') {
        return path.starts_with(&prefix);
    }
    path.strip_prefix(&prefix)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn strip_verbatim_disk_prefix(value: &str) -> &str {
    let Some(rest) = value
        .strip_prefix(r"\\?\")
        .or_else(|| value.strip_prefix("//?/"))
    else {
        return value;
    };
    if is_drive_path(rest) {
        rest
    } else {
        value
    }
}

fn is_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_separator(byte: u8) -> bool {
    byte == b'/' || byte == b'\\'
}

fn is_share_root(value: &str) -> bool {
    let normalized = value.replace('\\', "/");
    if !normalized.starts_with("//") || normalized.starts_with("//?/") {
        return false;
    }
    normalized
        .trim_end_matches('/')
        .trim_start_matches("//")
        .split('/')
        .count()
        == 2
}

fn trim_trailing_separators(value: &mut String) {
    if value.is_empty() || is_share_root(value) {
        return;
    }

    let min_len = if value.starts_with('/') || value.starts_with('\\') {
        1
    } else if is_drive_path(value) && value.as_bytes().get(2).is_some_and(|b| is_separator(*b)) {
        3
    } else {
        0
    };

    while value.len() > min_len && value.as_bytes().last().is_some_and(|b| is_separator(*b)) {
        value.pop();
    }
}

fn wsl_mounted_drive_parts(value: &str) -> Option<(&str, &str)> {
    let without_unc = value.strip_prefix("//")?;
    let components: Vec<&str> = without_unc.split('/').collect();
    let server = *components.first()?;
    if server != "wsl.localhost" && server != "wsl$" {
        return None;
    }
    let distro = *components.get(1)?;
    let mnt = *components.get(2)?;
    let drive = *components.get(3)?;
    if mnt != "mnt"
        || drive.len() != 1
        || !drive
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
    {
        return None;
    }

    let prefix_len = 2 + server.len() + 1 + distro.len() + 1 + mnt.len() + 1;
    Some((&value[..prefix_len], &value[prefix_len..]))
}

#[cfg(test)]
#[path = "normalize_tests.rs"]
mod tests;
