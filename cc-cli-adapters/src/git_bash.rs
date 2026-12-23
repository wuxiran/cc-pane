//! Windows 上找 Git Bash：Claude Code 有它就用它执行 hook 和 statusLine，没有才用 PowerShell。

use std::path::{Path, PathBuf};

/// Claude Code 认的环境变量，用户用它指定 bash 的位置。
const PATH_OVERRIDE_ENV: &str = "CLAUDE_CODE_GIT_BASH_PATH";

pub fn find() -> Option<PathBuf> {
    let env_dir = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let install_roots = [
        env_dir("ProgramFiles").map(|dir| dir.join("Git")),
        env_dir("ProgramFiles(x86)").map(|dir| dir.join("Git")),
        env_dir("LOCALAPPDATA").map(|dir| dir.join("Programs").join("Git")),
    ];
    find_in(
        env_dir(PATH_OVERRIDE_ENV),
        std::env::split_paths(&path),
        install_roots.into_iter().flatten(),
    )
}

/// 不直接找 PATH 里的 `bash.exe`：System32 和 WindowsApps 里那个是 WSL 的。
/// 改为从 `git.exe` 往上找安装目录（`cmd`、`bin`、`mingw64\bin` 三种位置）。
fn find_in(
    configured: Option<PathBuf>,
    path_dirs: impl Iterator<Item = PathBuf>,
    install_roots: impl Iterator<Item = PathBuf>,
) -> Option<PathBuf> {
    let bash_under = |root: &Path| {
        let bash = root.join("bin").join("bash.exe");
        bash.is_file().then_some(bash)
    };
    configured.filter(|path| path.is_file()).or_else(|| {
        path_dirs
            .filter(|dir| dir.join("git.exe").is_file())
            .find_map(|dir| dir.ancestors().skip(1).take(2).find_map(bash_under))
            .or_else(|| install_roots.into_iter().find_map(|root| bash_under(&root)))
    })
}

#[cfg(test)]
#[path = "git_bash_tests.rs"]
mod tests;
