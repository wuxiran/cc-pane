#[cfg(any(target_os = "linux", test))]
fn detect_display_server(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
) -> Option<&'static str> {
    match session_type
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("wayland") => return Some("wayland"),
        Some("x11") => return Some("x11"),
        _ => {}
    }

    if wayland_display.is_some_and(|value| !value.trim().is_empty()) {
        return Some("wayland");
    }
    if x11_display.is_some_and(|value| !value.trim().is_empty()) {
        return Some("x11");
    }
    None
}

#[tauri::command]
pub fn get_display_server() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        detect_display_server(
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
            std::env::var("DISPLAY").ok().as_deref(),
        )
        .map(str::to_owned)
    }

    #[cfg(not(target_os = "linux"))]
    None
}

/// macOS 隐私保护（TCC）状态：本 app 是否有完全磁盘访问权限 + 终端 daemon 的归属是否已漂移。
/// 非 macOS 返回 `None`（前端据此不显示任何提示）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPrivacyStatusDto {
    pub full_disk_access: cc_panes_core::utils::macos_privacy::FullDiskAccess,
    /// 正在用的终端 daemon 是上一次 app 运行时拉起的：它新开的会话的隐私授权不记在 CC-Panes 名下。
    pub daemon_attribution_drifted: bool,
}

#[tauri::command]
pub async fn get_macos_privacy_status() -> Option<MacPrivacyStatusDto> {
    let status = tauri::async_runtime::spawn_blocking(
        cc_panes_core::utils::macos_privacy::probe_mac_privacy,
    )
    .await
    .ok()
    .flatten()?;
    Some(MacPrivacyStatusDto {
        full_disk_access: status.full_disk_access,
        daemon_attribution_drifted: crate::services::daemon_attribution_drifted(),
    })
}

/// 打开「系统设置 → 隐私与安全性 → 完全磁盘访问权限」。App 无法代用户勾选，只能把面板打开。
#[tauri::command]
pub fn open_macos_full_disk_access_settings() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
            .current_dir("/")
            .status()
            .map_err(|error| error.to_string())
            .and_then(|status| {
                status
                    .success()
                    .then_some(())
                    .ok_or_else(|| format!("open exited with {status}"))
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err("only available on macOS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::detect_display_server;

    #[test]
    fn explicit_session_type_has_priority() {
        assert_eq!(
            detect_display_server(Some("wayland"), None, Some(":0")),
            Some("wayland")
        );
        assert_eq!(
            detect_display_server(Some(" X11 "), Some("wayland-0"), None),
            Some("x11")
        );
    }

    #[test]
    fn falls_back_to_display_environment() {
        assert_eq!(
            detect_display_server(None, Some("wayland-0"), Some(":0")),
            Some("wayland")
        );
        assert_eq!(
            detect_display_server(None, Some(""), Some(":0")),
            Some("x11")
        );
        assert_eq!(detect_display_server(None, Some(" "), Some("")), None);
    }
}
