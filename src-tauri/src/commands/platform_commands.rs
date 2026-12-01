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
    /// 「辅助功能」（控制键盘鼠标 / 操作其他 App）：会话里的 CLI 用 osascript、自动化工具操作桌面时需要。
    pub accessibility: bool,
}

#[cfg(target_os = "macos")]
mod accessibility {
    use std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
        static kAXTrustedCheckOptionPrompt: *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFRelease(value: *const c_void);
    }

    /// 本进程（= 它拉起的 CLI 会话的 responsible app）是否已被授予「辅助功能」。不弹窗。
    pub fn trusted() -> bool {
        // SAFETY: 无参数的系统查询。
        unsafe { AXIsProcessTrusted() != 0 }
    }

    /// 请系统弹出「“CC-Panes”想要控制这台电脑」并把本 App 加进辅助功能列表（已授权时不弹）。
    pub fn request() -> bool {
        // SAFETY: 用系统常量构造只含一个键值的 CFDictionary，用完释放；指针都来自系统框架。
        unsafe {
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let options = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                &kCFTypeDictionaryKeyCallBacks as *const c_void,
                &kCFTypeDictionaryValueCallBacks as *const c_void,
            );
            let trusted = AXIsProcessTrustedWithOptions(options) != 0;
            if !options.is_null() {
                CFRelease(options);
            }
            trusted
        }
    }
}

#[tauri::command]
pub async fn get_macos_privacy_status() -> Option<MacPrivacyStatusDto> {
    let status = tauri::async_runtime::spawn_blocking(
        cc_panes_core::utils::macos_privacy::probe_mac_privacy,
    )
    .await
    .ok()
    .flatten()?;
    #[cfg(target_os = "macos")]
    let accessibility = accessibility::trusted();
    #[cfg(not(target_os = "macos"))]
    let accessibility = false;
    Some(MacPrivacyStatusDto {
        full_disk_access: status.full_disk_access,
        daemon_attribution_drifted: crate::services::daemon_attribution_drifted(),
        accessibility,
    })
}

fn open_privacy_pane(anchor: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(format!(
                "x-apple.systempreferences:com.apple.preference.security?{anchor}"
            ))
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
        let _ = anchor;
        Err("only available on macOS".to_string())
    }
}

/// 打开「系统设置 → 隐私与安全性 → 辅助功能」。
#[tauri::command]
pub fn open_macos_accessibility_settings() -> Result<(), String> {
    open_privacy_pane("Privacy_Accessibility")
}

/// 申请「辅助功能」：让系统弹授权提示并把 CC-Panes 加进列表（用户仍需在系统设置里打开开关）。
/// 返回当前是否已授权。
#[tauri::command]
pub fn request_macos_accessibility_access() -> bool {
    #[cfg(target_os = "macos")]
    {
        accessibility::request()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 打开「系统设置 → 隐私与安全性 → 完全磁盘访问权限」。App 无法代用户勾选，只能把面板打开。
#[tauri::command]
pub fn open_macos_full_disk_access_settings() -> Result<(), String> {
    open_privacy_pane("Privacy_AllFiles")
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
