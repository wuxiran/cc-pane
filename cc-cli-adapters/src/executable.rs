//! CLI 可执行文件解析：PATH → 常见安装目录 → login shell → 重读机器环境

mod environment;
mod search_dirs;

pub(crate) use environment::fresh_environment_dirs;
pub use environment::resolve_login_shell;
pub use search_dirs::{compare_version_dir_names, extra_unix_tool_dirs, nvm_node_bin_dirs};

#[cfg(not(windows))]
use environment::login_shell_path_dirs;
use search_dirs::candidate_executable_dirs;

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

/// Resolve a CLI executable from the process PATH plus common user install
/// locations. macOS GUI apps may start without a login-shell PATH, so relying
/// on `which` alone misses tools installed by nvm/npm, Homebrew, Cargo, etc.
pub fn resolve_executable(executable: &str) -> Result<PathBuf> {
    // `which` 在 Windows 上会把**无扩展名的裸文件**当成命中直接返回。
    // npm 全局安装会在 `xxx.cmd` 旁放一个同名的 sh 脚本（claude / opencode 都是），
    // 而 `CreateProcessW` 对 sh 脚本报 `os error 193: 不是有效的 Win32 应用程序`。
    //
    // 下面的 `find_executable_in_dirs` 早就按 PATHEXT 处理了这一情形（opencode 那次修的），
    // 但那段逻辑此前被这里的短路挡住，永远执行不到 —— claude 又踩了同一个坑。
    // 现在只接受**扩展名可执行**的 which 结果，否则落到扩展名感知的查找。
    if let Ok(path) = which::which(executable) {
        if is_directly_executable(&path) {
            return Ok(path);
        }
    }

    if let Some(found) = find_executable_in_dirs(
        executable,
        &candidate_executable_dirs(),
        &executable_extensions(),
    ) {
        return Ok(found);
    }

    // 最后兜底：同步抓一次 login-shell PATH（进程级缓存，最多阻塞一次）。
    // 覆盖首启无 cached_path 的窗口期与非白名单包管理器（macOS GUI 环境）。
    #[cfg(not(windows))]
    {
        let extra_dirs = login_shell_path_dirs();
        if !extra_dirs.is_empty() {
            if let Some(found) =
                find_executable_in_dirs(executable, extra_dirs, &executable_extensions())
            {
                return Ok(found);
            }
        }
    }

    // 常驻进程的环境是启动那一刻的快照：上面全部落空时重读一次「机器当前」的环境
    // （Windows 注册表 / Unix login shell，限频见 ENVIRONMENT_REFRESH_INTERVAL），
    // 让陈旧环境自愈而不是把锅甩给用户去重装。见 fresh_environment_dirs。
    let fresh_dirs = fresh_environment_dirs();
    if !fresh_dirs.is_empty() {
        if let Some(found) =
            find_executable_in_dirs(executable, &fresh_dirs, &executable_extensions())
        {
            return Ok(found);
        }
    }

    Err(anyhow!(
        "{} CLI not found in PATH or common install locations",
        executable
    ))
}

/// 该路径能否被 `CreateProcessW` / `exec` 直接执行。
///
/// Windows：必须带 PATHEXT 里的扩展名。裸文件多半是 npm 装出来的 sh shim，
/// 直接 spawn 会得到 `os error 193`，且报错里既不提 shim 也不提扩展名，
/// 看着完全像是我们把路径拼错了。
/// 非 Windows：可执行位由调用方/OS 判断，这里恒为真。
fn is_directly_executable(path: &Path) -> bool {
    #[cfg(windows)]
    {
        let extensions = executable_extensions();
        if extensions.is_empty() {
            return true;
        }
        match path.extension().and_then(|value| value.to_str()) {
            Some(ext) => {
                let dotted = format!(".{}", ext.to_ascii_lowercase());
                extensions.contains(&dotted)
            }
            None => false,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

#[cfg(windows)]
pub(crate) fn executable_extensions() -> Vec<String> {
    let from_env = std::env::var("PATHEXT")
        .ok()
        .map(|value| {
            value
                .split(';')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| {
                    if value.starts_with('.') {
                        value.to_ascii_lowercase()
                    } else {
                        format!(".{}", value.to_ascii_lowercase())
                    }
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let defaults = [".exe", ".cmd", ".bat", ".com"];
    let mut ordered = Vec::new();
    for value in from_env
        .into_iter()
        .chain(defaults.into_iter().map(str::to_string))
    {
        if !ordered.iter().any(|existing| existing == &value) {
            ordered.push(value);
        }
    }
    ordered
}

#[cfg(not(windows))]
pub(crate) fn executable_extensions() -> Vec<String> {
    Vec::new()
}

pub(crate) fn find_executable_in_dirs(
    executable: &str,
    dirs: &[PathBuf],
    extensions: &[String],
) -> Option<PathBuf> {
    let has_extension = Path::new(executable).extension().is_some();

    for dir in dirs {
        // Windows（extensions 非空）下扩展名缺失的裸文件不可直接执行——npm 全局
        // 安装会在 .cmd shim 旁放同名 sh 脚本（如 `opencode`），命中它会导致
        // CreateProcess 启动失败，必须继续用 PATHEXT 扩展名探测。
        let direct = dir.join(executable);
        if direct.is_file() && (has_extension || extensions.is_empty()) {
            return Some(direct);
        }

        if has_extension {
            continue;
        }

        for extension in extensions {
            let candidate = dir.join(format!("{}{}", executable, extension));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

pub fn normalize_cli_command(command: &str) -> &str {
    let command = command.trim();
    if command.len() >= 2 {
        let bytes = command.as_bytes();
        if (bytes[0] == b'"' && bytes[command.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[command.len() - 1] == b'\'')
        {
            return command[1..command.len() - 1].trim();
        }
    }
    command
}

#[cfg(test)]
#[path = "executable_tests.rs"]
mod tests;
