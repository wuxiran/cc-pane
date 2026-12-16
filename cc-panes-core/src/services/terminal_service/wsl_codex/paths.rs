//! 宿主路径 → WSL `/mnt/...` 路径。

#[cfg(windows)]
use anyhow::{anyhow, Result};

#[cfg(windows)]
pub(in super::super) fn windows_path_to_wsl(path: &std::path::Path) -> Option<String> {
    cc_panes_paths::drive_to_wsl_posix(&path.to_string_lossy())
}

#[cfg(not(windows))]
pub(in super::super) fn windows_path_to_wsl(_path: &std::path::Path) -> Option<String> {
    None
}

#[cfg(windows)]
pub(super) fn translate_wsl_managed_path(path: &str) -> Result<String> {
    windows_path_to_wsl(std::path::Path::new(path)).ok_or_else(|| {
        anyhow!(
            "Failed to translate managed Provider path to WSL path: {}",
            path
        )
    })
}

#[cfg(windows)]
pub(super) fn translate_wsl_managed_env_value(key: &str, value: &str) -> Result<String> {
    if matches!(
        key,
        "CLAUDE_CONFIG_DIR"
            | "KIMI_SHARE_DIR"
            | "CRUSH_GLOBAL_CONFIG"
            | "CRUSH_GLOBAL_DATA"
            | "OPENCODE_CONFIG"
            | "OPENCODE_TUI_CONFIG"
    ) {
        translate_wsl_managed_path(value)
    } else {
        Ok(value.to_string())
    }
}
