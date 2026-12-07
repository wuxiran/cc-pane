//! 通知卡片窗口（notify-popup）的 IPC 入口。状态与窗口逻辑见
//! `services/notify_popup_service.rs` 与 `services/notify_popup_window.rs`。

use crate::services::notify_popup_service::{PopupCard, WatchEntry};
use crate::services::{notify_popup_window, NotifyPopupService};
use crate::utils::AppResult;
use std::sync::Arc;
use tauri::{AppHandle, State};
use tracing::debug;

/// 卡片窗口挂载时拉全量卡片（之后靠 `notify-popup:cards` 推送）。
#[tauri::command]
pub fn get_notify_popup_cards(service: State<'_, Arc<NotifyPopupService>>) -> Vec<PopupCard> {
    service.cards()
}

/// 关闭一张卡；队列空了窗口随之销毁。
#[tauri::command]
pub fn dismiss_notify_popup_card(app: AppHandle, id: String) -> AppResult<()> {
    debug!(%id, "cmd::dismiss_notify_popup_card");
    notify_popup_window::dismiss_card(&app, &id);
    Ok(())
}

/// 卡片窗口上报内容高度（逻辑像素），后端据此改窗口尺寸并重新贴角。
#[tauri::command]
pub fn resize_notify_popup(app: AppHandle, height: f64) -> AppResult<()> {
    notify_popup_window::resize(&app, height);
    Ok(())
}

/// 主窗口上报「哪些会话在哪个窗口里可见」，用于「正盯着就不弹」与看到即收卡。
#[tauri::command]
pub fn report_notify_watch_state(app: AppHandle, entries: Vec<WatchEntry>) -> AppResult<()> {
    notify_popup_window::report_watch(&app, entries);
    Ok(())
}

/// 主窗口对「完成时直接弹出终端」的回执：失败时回退成卡片。
#[tauri::command]
pub fn resolve_notify_popup_pop_out(
    app: AppHandle,
    card_id: String,
    popped_out: bool,
) -> AppResult<()> {
    debug!(%card_id, popped_out, "cmd::resolve_notify_popup_pop_out");
    notify_popup_window::resolve_auto_pop_out(&app, &card_id, popped_out);
    Ok(())
}
