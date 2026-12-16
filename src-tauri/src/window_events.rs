//! 所有窗口共用的窗口事件处理：关到托盘、弹出窗口回收、焦点修复。

use crate::commands;
#[cfg(target_os = "macos")]
use crate::macos_window::force_webview_focus;
use crate::services::{self, SettingsService};
use std::sync::Arc;
use tauri::{Emitter, Manager, WindowEvent};
use tracing::error;

fn should_close_main_window_to_tray(window: &tauri::Window) -> bool {
    if cfg!(target_os = "linux") {
        return false;
    }

    window
        .app_handle()
        .try_state::<Arc<SettingsService>>()
        .map(|settings| settings.get_settings().general.close_to_tray)
        .unwrap_or(false)
}

pub(crate) fn handle_window_event(window: &tauri::Window, event: &WindowEvent) {
    // 某窗口获得焦点 = 用户看到了在该窗口里可见的会话：收起它们的通知卡片。
    if let WindowEvent::Focused(true) = event {
        services::notify_popup_window::on_window_focused(window.app_handle(), window.label());
    }
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            if window.label() == "main" {
                if should_close_main_window_to_tray(window) {
                    // 主窗口关闭 → 隐藏到托盘（不退出）
                    match window.hide() {
                        Ok(()) => api.prevent_close(),
                        Err(e) => {
                            error!("failed to hide main window to tray: {e}");
                            api.prevent_close();
                            window.app_handle().exit(0);
                        }
                    }
                } else {
                    api.prevent_close();
                    window.app_handle().exit(0);
                }
            } else if window.label().starts_with("popup-") {
                // 弹出窗口正在关闭（不阻止关闭）。仅作状态提示：回收标签要等
                // WindowEvent::Destroyed 发出的 popup-window-destroyed。
                let label = window.label().to_string();
                let _ = window.app_handle().emit("popup-window-closing", &label);
                // 快捷终端窗口关掉后「哪条会话住在快捷窗口里」这条映射就失效了
                // （PTY 本身仍活着）。不清会让主窗口把会话定位到一个已不存在的窗口。
                if label == commands::QUICK_TERMINAL_LABEL {
                    commands::clear_quick_terminal_session(window.app_handle());
                }
            }
        }
        // 弹出窗口真正销毁后才通知主窗口回收标签：CloseRequested 只是关闭请求，
        // 窗口（及其中的终端视图）此时还活着，在那时回收会让主窗口与弹出窗口
        // 同时挂着同一条 PTY。
        WindowEvent::Destroyed if window.label().starts_with("popup-") => {
            let label = window.label().to_string();
            let _ = window.app_handle().emit("popup-window-destroyed", &label);
        }
        #[cfg(target_os = "macos")]
        WindowEvent::Focused(true) if window.label() == "main" => {
            if let Some(ww) = window.app_handle().get_webview_window("main") {
                force_webview_focus(&ww);
            }
        }
        _ => {}
    }
}
