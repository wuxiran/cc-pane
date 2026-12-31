use crate::services::notification_preferences::{
    LayoutSound, NotificationPreferenceService, NotificationPreferences,
};
use crate::services::{notify_popup_window, tray_menu::TrayMenuController, NotificationService};
use crate::utils::{AppError, AppResult};
use std::{path::PathBuf, sync::Arc};
use tauri::{AppHandle, Emitter, Manager, State};

fn publish(app: &AppHandle, result: NotificationPreferences) -> AppResult<NotificationPreferences> {
    app.emit("notification-preferences-changed", &result)
        .map_err(|e| AppError::from(e.to_string()))?;
    Ok(result)
}

#[tauri::command]
pub fn get_notification_preferences(
    service: State<'_, Arc<NotificationPreferenceService>>,
) -> NotificationPreferences {
    service.get()
}

#[tauri::command]
pub async fn set_notification_snooze(
    app: AppHandle,
    service: State<'_, Arc<NotificationPreferenceService>>,
    session_id: String,
    until: Option<u64>,
) -> AppResult<NotificationPreferences> {
    let service = service.inner().clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || service.set_snooze(&session_id, until))
            .await
            .map_err(|e| AppError::from(e.to_string()))??;
    if until.is_none() {
        resurface_waiting(&app);
    }
    publish(&app, result)
}

/// 恢复提醒：静音期间来的、还没处理的审批立刻补一次，不等定时检查。
fn resurface_waiting(app: &AppHandle) {
    let service = app.state::<Arc<NotificationService>>().inner().clone();
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || service.resurface_waiting(&app));
}

/// 全局静音到 `until`（ms 时间戳），None = 恢复提醒。与托盘「暂停所有提醒」是同一个状态。
#[tauri::command]
pub async fn set_notification_mute(
    app: AppHandle,
    service: State<'_, Arc<NotificationPreferenceService>>,
    until: Option<u64>,
) -> AppResult<NotificationPreferences> {
    let service = service.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || service.mute_until(until))
        .await
        .map_err(|e| AppError::from(e.to_string()))??;
    if until.is_some() {
        notify_popup_window::clear_cards(&app);
    } else {
        resurface_waiting(&app);
    }
    if let Some(tray) = app.try_state::<Arc<TrayMenuController>>() {
        tray.inner().refresh();
    }
    publish(&app, result)
}

#[tauri::command]
pub async fn set_layout_notification_sound(
    app: AppHandle,
    service: State<'_, Arc<NotificationPreferenceService>>,
    layout_id: String,
    sound: LayoutSound,
) -> AppResult<NotificationPreferences> {
    let service = service.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || service.set_sound(&layout_id, sound))
        .await
        .map_err(|e| AppError::from(e.to_string()))??;
    publish(&app, result)
}

#[tauri::command]
pub async fn import_notification_sound(
    service: State<'_, Arc<NotificationPreferenceService>>,
    path: String,
) -> AppResult<LayoutSound> {
    let service = service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || service.import_sound(&PathBuf::from(path)))
        .await
        .map_err(|e| AppError::from(e.to_string()))?
}

#[tauri::command]
pub fn get_notification_sound_path(
    service: State<'_, Arc<NotificationPreferenceService>>,
    asset: String,
) -> AppResult<String> {
    Ok(service.sound_path(&asset)?.to_string_lossy().into_owned())
}
