//! 系统托盘。

use crate::screenshot_trigger::CAPTURING;
use crate::services::{
    self, OrchestratorService, SettingsService, TaskBindingService, TerminalBackendState,
    WorkspaceService,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    Manager,
};

pub(super) fn install_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let tray = build_tray_icon(app)?;
    start_tray_menu_controller(app, &tray);
    Ok(())
}

fn build_tray_icon(app: &tauri::App) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    // macOS 菜单栏约定用单色 template 图标，由系统按明暗着色；其余平台仍用彩色图标。
    #[cfg(target_os = "macos")]
    let icon_bytes: &[u8] = include_bytes!("../../icons/tray-template.png");
    #[cfg(not(target_os = "macos"))]
    let icon_bytes: &[u8] = include_bytes!("../../icons/32x32.png");
    let icon = tauri::image::Image::from_bytes(icon_bytes)?;

    let tooltip = if cfg!(debug_assertions) {
        "CC-Panes [DEV]"
    } else {
        "CC-Panes"
    };
    let tray = TrayIconBuilder::new()
        .icon(icon)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip(tooltip)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            if let Some(controller) =
                app.try_state::<Arc<services::tray_menu::TrayMenuController>>()
            {
                controller
                    .inner()
                    .clone()
                    .handle_menu_event(event.id.as_ref());
            }
        })
        .on_tray_icon_event(|tray, event| {
            // 左键单击托盘图标 → 显示窗口
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                // 截图期间不恢复窗口
                if CAPTURING.load(Ordering::SeqCst) {
                    return;
                }
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
        })
        .build(app)?;
    Ok(tray)
}

/// 动态托盘菜单控制器：右键菜单结构由 build_menu_spec 纯函数决策，
/// 会话状态/偏好/生命周期事件驱动 300ms 节流重建（services/tray_menu.rs）。
fn start_tray_menu_controller(app: &tauri::App, tray: &TrayIcon) {
    let tray_orchestrator = app.state::<Arc<OrchestratorService>>().inner().clone();
    let tray_controller = Arc::new(services::tray_menu::TrayMenuController::new(
        app.handle().clone(),
        tray.clone(),
        app.state::<Arc<SettingsService>>().inner().clone(),
        app.state::<Arc<TerminalBackendState>>().inner().clone(),
        tray_orchestrator.clone(),
        app.state::<Arc<TaskBindingService>>().inner().clone(),
        app.state::<Arc<WorkspaceService>>().inner().clone(),
        app.state::<Arc<services::notification_preferences::NotificationPreferenceService>>()
            .inner()
            .clone(),
    ));
    app.manage(tray_controller.clone());
    tray_controller.refresh();

    // 会话状态跃迁（hook 状态机 broadcast）→ 节流刷新
    {
        let mut rx = tray_orchestrator
            .session_state_machine()
            .subscribe_transitions();
        let controller = tray_controller.clone();
        tauri::async_runtime::spawn(async move {
            while rx.recv().await.is_ok() {
                controller.refresh();
            }
        });
    }
    // 会话退出/被杀、偏好变更 → 刷新数量与勾选态
    {
        use tauri::Listener;
        for event_name in [
            cc_panes_core::constants::events::TERMINAL_EXIT,
            cc_panes_core::constants::events::SESSION_KILLED,
            services::tray_menu::PREFS_CHANGED_EVENT,
        ] {
            let controller = tray_controller.clone();
            app.listen_any(event_name, move |_| controller.refresh());
        }
    }
    // 慢速兜底 tick：时长文案推进 + 无 hook 会话的进出
    {
        let controller = tray_controller.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                controller.refresh();
            }
        });
    }
}
