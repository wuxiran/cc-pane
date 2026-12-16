//! 全局快捷键。

use crate::services::SettingsService;
#[cfg(any(target_os = "windows", target_os = "macos"))]
use crate::trigger_screenshot;
use std::sync::Arc;
use tauri::Manager;
use tracing::error;

/// 注册截图全局快捷键（Windows / macOS 原生选区）
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(super) fn register_screenshot_shortcut(app: &tauri::App) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let settings_svc = app.state::<Arc<SettingsService>>();
    let settings = settings_svc.get_settings();
    let shortcut_str = settings.screenshot.shortcut.clone();
    if !shortcut_str.is_empty() {
        if let Ok(shortcut) = shortcut_str.parse::<tauri_plugin_global_shortcut::Shortcut>() {
            let app_handle = app.handle().clone();
            let settings_service = settings_svc.inner().clone();
            if let Err(e) = app
                .global_shortcut()
                .on_shortcut(shortcut, move |_app, _sc, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        trigger_screenshot(&app_handle, settings_service.clone());
                    }
                })
            {
                error!(
                    "[screenshot] Failed to register shortcut '{}': {}",
                    shortcut_str, e
                );
            }
        } else {
            error!("[screenshot] Invalid shortcut format: {}", shortcut_str);
        }
    }
}

/// 注册全局快捷终端热键（docs/105 F1，全平台；注册失败只记日志不阻断启动）
pub(super) fn register_quick_terminal_shortcut(app: &tauri::App) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let settings_svc = app.state::<Arc<SettingsService>>();
    let quick = settings_svc.get_settings().quick_terminal;
    if quick.enabled && !quick.shortcut.is_empty() {
        if let Ok(shortcut) = quick
            .shortcut
            .parse::<tauri_plugin_global_shortcut::Shortcut>()
        {
            let app_handle = app.handle().clone();
            if let Err(e) = app
                .global_shortcut()
                .on_shortcut(shortcut, move |_app, _sc, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        crate::commands::spawn_toggle_quick_terminal(&app_handle);
                    }
                })
            {
                error!(
                    "[quick-terminal] Failed to register shortcut '{}': {}",
                    quick.shortcut, e
                );
            }
        } else {
            error!(
                "[quick-terminal] Invalid shortcut format: {}",
                quick.shortcut
            );
        }
    }
}
