//! 开机自动启动（`--login-launch`）：不抢焦点；开着「关闭到托盘」时直接待在托盘里。

use crate::services::{background_startup::launched_at_login, SettingsService};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::Manager;
use tracing::info;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoginWindow {
    /// 用户自己打开的：照常显示并取得焦点。
    Normal,
    /// 显示，但留在用户正在用的窗口后面。
    Background,
    /// 不显示，从托盘打开。
    Tray,
}

/// `has_tray`：Linux 桌面可能没有托盘区，藏起来就找不回来了（与关闭窗口时的判断一致）。
fn login_window(at_login: bool, close_to_tray: bool, has_tray: bool) -> LoginWindow {
    match (at_login, close_to_tray && has_tray) {
        (false, _) => LoginWindow::Normal,
        (true, true) => LoginWindow::Tray,
        (true, false) => LoginWindow::Background,
    }
}

/// 启动后多久之内算「刚自启」。过了就和用户自己打开的没有区别。
const SETTLE: Duration = Duration::from_secs(10);

/// 启动时定一次（连同时刻），之后改设置不影响这次启动。
fn started() -> (LoginWindow, Instant) {
    static STARTED: OnceLock<(LoginWindow, Instant)> = OnceLock::new();
    *STARTED.get_or_init(|| {
        let at_login = launched_at_login();
        let close_to_tray = at_login && SettingsService::new().get_settings().general.close_to_tray;
        let mode = login_window(at_login, close_to_tray, !cfg!(target_os = "linux"));
        (mode, Instant::now())
    })
}

fn current() -> LoginWindow {
    started().0
}

fn is_settling(mode: LoginWindow, since_start: Duration) -> bool {
    mode != LoginWindow::Normal && since_start < SETTLE
}

/// 开机自启刚起来的那几秒：此时不该把应用激活到最前。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn settling() -> bool {
    let (mode, at) = started();
    is_settling(mode, at.elapsed())
}

/// 建窗之前：别先显示再藏，也别取得焦点。
pub(crate) fn prepare_main_window(context: &mut tauri::Context<tauri::Wry>) {
    let mode = current();
    for window in &mut context.config_mut().app.windows {
        if window.label == "main" {
            apply_to_config(mode, window);
        }
    }
}

fn apply_to_config(mode: LoginWindow, window: &mut tauri::utils::config::WindowConfig) {
    if mode != LoginWindow::Normal {
        window.focus = false;
    }
    if mode == LoginWindow::Tray {
        window.visible = false;
    }
}

/// setup 末尾（托盘已建好、窗口大小已恢复；Windows 上恢复最大化会把窗口显示出来）。
pub(crate) fn finish(app: &tauri::App) {
    let mode = current();
    if mode == LoginWindow::Normal {
        return;
    }
    if mode == LoginWindow::Tray {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.hide();
        }
    }
    #[cfg(target_os = "macos")]
    crate::macos_window::give_focus_back();
    info!(?mode, "[boot] started at login without taking the focus");
}

#[cfg(test)]
#[path = "login_launch_tests.rs"]
mod tests;
