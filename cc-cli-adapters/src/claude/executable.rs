//! claude 可执行文件解析与 Windows npm shim 改写

use super::ClaudeAdapter;
use crate::resolve_executable;
#[cfg(windows)]
use anyhow::anyhow;
use anyhow::Result;
#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(any(windows, test))]
use tracing::{info, warn};

impl ClaudeAdapter {
    pub(super) fn resolve_claude_path() -> Result<PathBuf> {
        #[cfg(not(windows))]
        {
            resolve_executable("claude")
        }

        #[cfg(windows)]
        {
            if let Ok(path) = resolve_executable("claude") {
                return Ok(path);
            }

            if let Some(path) = Self::find_windows_claude_path() {
                return Ok(path);
            }

            Err(anyhow!("claude CLI not found in PATH"))
        }
    }

    #[cfg(windows)]
    fn find_windows_claude_path() -> Option<PathBuf> {
        let mut dirs = Vec::new();

        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join("AppData").join("Roaming").join("npm"));
            dirs.push(home.join("scoop").join("shims"));
        }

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

        if let Ok(path_var) = std::env::var("PATH") {
            dirs.extend(std::env::split_paths(&path_var));
        }

        let extensions = Self::windows_executable_extensions();
        Self::find_executable_in_dirs("claude", &dirs, &extensions)
    }

    #[cfg(any(windows, test))]
    fn find_executable_in_dirs(
        executable: &str,
        dirs: &[PathBuf],
        extensions: &[String],
    ) -> Option<PathBuf> {
        let has_extension = Path::new(executable).extension().is_some();
        let mut seen = Vec::new();

        for dir in dirs {
            if dir.as_os_str().is_empty() || !dir.is_dir() {
                continue;
            }

            let normalized = dir.to_string_lossy().to_ascii_lowercase();
            if seen.iter().any(|value| value == &normalized) {
                continue;
            }
            seen.push(normalized);

            let direct = dir.join(executable);
            if direct.is_file() {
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

    #[cfg(windows)]
    fn windows_executable_extensions() -> Vec<String> {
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

    #[cfg(any(windows, test))]
    fn is_windows_batch_file(path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| {
                let ext = ext.to_ascii_lowercase();
                ext == "cmd" || ext == "bat"
            })
            .unwrap_or(false)
    }

    #[cfg(any(windows, test))]
    fn claude_cli_js_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
        let dir = shim_path.parent()?;
        let cli_js = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("cli.js");

        cli_js.is_file().then_some(cli_js)
    }

    #[cfg(any(windows, test))]
    fn claude_native_binary_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
        let dir = shim_path.parent()?;
        let exe = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code")
            .join("bin")
            .join("claude.exe");

        exe.is_file().then_some(exe)
    }

    #[cfg(any(windows, test))]
    fn node_for_npm_shim(shim_path: &Path) -> Option<PathBuf> {
        let dir = shim_path.parent()?;
        let adjacent_node = dir.join("node.exe");
        if adjacent_node.is_file() {
            return Some(adjacent_node);
        }

        #[cfg(windows)]
        {
            which::which("node").ok()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    #[cfg(any(windows, test))]
    pub(super) fn windows_npm_shim_invocation(
        path: &Path,
        args: Vec<String>,
    ) -> (String, Vec<String>) {
        if !Self::is_windows_batch_file(path) {
            return (path.to_string_lossy().into_owned(), args);
        }

        if let Some(exe) = Self::claude_native_binary_for_npm_shim(path) {
            info!(
                shim = %path.display(),
                command = %exe.display(),
                "claude: Windows npm shim resolved to packaged native binary"
            );
            return (exe.to_string_lossy().into_owned(), args);
        }

        match (
            Self::node_for_npm_shim(path),
            Self::claude_cli_js_for_npm_shim(path),
        ) {
            (Some(node), Some(cli_js)) => {
                let mut effective_args = vec![cli_js.to_string_lossy().into_owned()];
                effective_args.extend(args);
                (node.to_string_lossy().into_owned(), effective_args)
            }
            _ => {
                warn!(
                    command = %path.display(),
                    "claude: Windows npm shim detected but node/cli.js could not be resolved; launching shim directly"
                );
                (path.to_string_lossy().into_owned(), args)
            }
        }
    }
}

#[cfg(test)]
#[path = "executable_tests.rs"]
mod tests;
