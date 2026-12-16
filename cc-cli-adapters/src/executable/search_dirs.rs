//! PATH 之外的常见安装目录

use std::path::{Path, PathBuf};

/// Home-relative install roots probed beyond PATH. Returned before the
/// existence filter in `dedupe_existing_dirs`, so tests assert on this list
/// instead of `candidate_executable_dirs()` (machines without the tool would
/// otherwise drop the dir and flip the assertion).
fn home_fallback_cli_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".cargo").join("bin"),
        // Kiro（kiro-cli）/ Antigravity（agy）/ fx / Muse Code（muse）的官方
        // 安装脚本在 macOS/Linux 上都默认落到 ~/.local/bin。
        home.join(".local").join("bin"),
        // Bun's global bin dir (`bun install -g`, omp's documented install
        // path). The installer appends it to the user PATH, but an
        // already-running desktop app never sees that update.
        home.join(".bun").join("bin"),
    ]
}

pub(super) fn candidate_executable_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();

    if let Ok(path_var) = std::env::var("PATH") {
        extend_unique_dirs(&mut dirs, std::env::split_paths(&path_var));
    }

    if let Some(home) = dirs::home_dir() {
        extend_unique_dirs(&mut dirs, home_fallback_cli_dirs(&home));

        #[cfg(not(windows))]
        {
            for app_dir in [".cc-panes", ".cc-panes-dev"] {
                let cached_path = home.join(app_dir).join("cached_path");
                if let Ok(value) = std::fs::read_to_string(cached_path) {
                    extend_unique_dirs(&mut dirs, std::env::split_paths(value.trim()));
                }
            }

            let nvm_dir = std::env::var_os("NVM_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".nvm"));
            extend_unique_dirs(
                &mut dirs,
                nvm_node_bin_dirs(&nvm_dir.join("versions").join("node")),
            );

            extend_unique_dirs(&mut dirs, extra_unix_tool_dirs(&home));
        }

        #[cfg(windows)]
        {
            extend_unique_dirs(
                &mut dirs,
                windows_user_cli_dirs(&home, std::env::var_os("GROK_HOME").as_deref()),
            );
        }
    }

    #[cfg(windows)]
    {
        if let Ok(app_data) = std::env::var("APPDATA") {
            dirs.push(PathBuf::from(app_data).join("npm"));
        }
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local_app_data)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links"),
            );
        }
        if let Ok(scoop_root) = std::env::var("SCOOP") {
            dirs.push(PathBuf::from(scoop_root).join("shims"));
        }
    }

    #[cfg(not(windows))]
    extend_unique_dirs(
        &mut dirs,
        [
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/opt/homebrew/sbin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/local/sbin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
            PathBuf::from("/usr/sbin"),
            PathBuf::from("/sbin"),
            PathBuf::from("/opt/local/bin"),
        ],
    );

    dedupe_existing_dirs(dirs)
}

#[cfg(windows)]
fn windows_user_cli_dirs(home: &Path, grok_home: Option<&std::ffi::OsStr>) -> Vec<PathBuf> {
    let mut dirs = vec![
        // npm and Scoop are the two common user-level Windows CLI locations.
        home.join("AppData").join("Roaming").join("npm"),
        home.join("scoop").join("shims"),
        // Grok's official installer uses ~/.grok/bin and may not update the
        // environment inherited by an already-running desktop app.
        home.join(".grok").join("bin"),
        // omp.sh's PowerShell installer drops the standalone omp.exe here and
        // only appends the directory to the persisted user PATH.
        home.join("AppData").join("Local").join("omp"),
        // Cursor Agent CLI installer: `%LOCALAPPDATA%\cursor-agent\cursor-agent.cmd`
        // （同目录还有 `agent.cmd`）。安装器不一定把该目录写入桌面 app 继承的 PATH。
        home.join("AppData").join("Local").join("cursor-agent"),
        // jcode 的 PowerShell 安装器（irm https://jcode.sh/install.ps1 | iex）
        // 把 jcode.exe 放在这里，PATH 更新对已运行的桌面 app 不可见。
        home.join("AppData").join("Local").join("jcode").join("bin"),
        // Antigravity CLI（agy）的 PowerShell/CMD 安装器把 agy.exe 放在
        // `%LOCALAPPDATA%\agy\bin`（install.ps1 的 TARGET_DIR），同样只写用户 PATH。
        home.join("AppData").join("Local").join("agy").join("bin"),
        // Muse Code 的 install.ps1 落在 `%LOCALAPPDATA%\Programs\muse`。
        home.join("AppData")
            .join("Local")
            .join("Programs")
            .join("muse"),
    ];
    if let Some(grok_home) = grok_home {
        let path = PathBuf::from(grok_home);
        dirs.push(path.join("bin"));
    }
    dirs
}

/// 版本目录名比较（`v20.11.1` 风格），数字段按数值比。
///
/// 不能用字符串/PathBuf 字典序：`v9.x > v20.x`（'9' > '2'）会把"最新版"
/// 挑成 v9，claude 装在 v20 时就找不到。非数字段退回字符串比较，缺段按 0。
pub fn compare_version_dir_names(a: &str, b: &str) -> std::cmp::Ordering {
    let normalize = |name: &str| -> Vec<String> {
        name.trim_start_matches(['v', 'V'])
            .split('.')
            .map(str::to_string)
            .collect()
    };
    let left = normalize(a);
    let right = normalize(b);
    let len = left.len().max(right.len());
    for index in 0..len {
        let l = left.get(index).map(String::as_str).unwrap_or("0");
        let r = right.get(index).map(String::as_str).unwrap_or("0");
        let ordering = match (l.parse::<u64>(), r.parse::<u64>()) {
            (Ok(ln), Ok(rn)) => ln.cmp(&rn),
            _ => l.cmp(r),
        };
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    std::cmp::Ordering::Equal
}

/// nvm 版本目录下所有 `<version>/bin`，按版本**降序**（最新在前）。
///
/// 参数化 versions 目录路径以便 tempdir 测试；只返回真实存在的 bin 目录。
pub fn nvm_node_bin_dirs(nvm_versions_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(nvm_versions_dir) else {
        return Vec::new();
    };
    let mut versions = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    versions.sort_by(|a, b| {
        let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        match (name_of(a), name_of(b)) {
            (Some(an), Some(bn)) => compare_version_dir_names(&bn, &an),
            _ => b.cmp(a),
        }
    });
    versions
        .into_iter()
        .map(|version| version.join("bin"))
        .filter(|bin| bin.is_dir())
        .collect()
}

/// Unix 侧常见包管理器的安装目录（bun / pnpm / volta / asdf / fnm）。
///
/// 这些目录都靠 shell 配置才进 PATH，macOS GUI 环境拿不到；不做存在性
/// 过滤（调用方各有过滤器：`dedupe_existing_dirs` / `append_sanitized_path_entry`）。
pub fn extra_unix_tool_dirs(home: &Path) -> Vec<PathBuf> {
    extra_unix_tool_dirs_with(
        home,
        std::env::var_os("PNPM_HOME").map(PathBuf::from),
        std::env::var_os("FNM_DIR").map(PathBuf::from),
    )
}

fn extra_unix_tool_dirs_with(
    home: &Path,
    pnpm_home: Option<PathBuf>,
    fnm_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut dirs = vec![
        home.join(".bun").join("bin"),
        home.join("Library").join("pnpm"),
        home.join(".volta").join("bin"),
        home.join(".asdf").join("shims"),
    ];
    if let Some(pnpm) = pnpm_home {
        dirs.push(pnpm);
    }
    let fnm = fnm_dir.unwrap_or_else(|| home.join(".local").join("share").join("fnm"));
    // fnm 的 node 实体在 node-versions/*/installation/bin，aliases/default 是稳定入口
    dirs.push(fnm.join("aliases").join("default").join("bin"));
    dirs.push(fnm);
    dirs
}

pub(super) fn extend_unique_dirs<I>(dirs: &mut Vec<PathBuf>, incoming: I)
where
    I: IntoIterator<Item = PathBuf>,
{
    for dir in incoming {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if !dirs.iter().any(|existing| existing == &dir) {
            dirs.push(dir);
        }
    }
}

pub(super) fn dedupe_existing_dirs(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        if !result.iter().any(|existing| existing == &dir) {
            result.push(dir);
        }
    }
    result
}

#[cfg(test)]
#[path = "search_dirs_tests.rs"]
mod tests;
