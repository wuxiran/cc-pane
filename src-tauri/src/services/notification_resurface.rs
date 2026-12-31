//! 静音期间来的「等你回答」：先记下来，静音到点或被取消时仍没处理就补一张卡。
//!
//! 攒着的卡片在内存里（`NotifyPopupService`），应用重启后不补；通知历史里始终有。

use super::{NotificationService, Outgoing};
use crate::services::notify_popup_service::{PopupCard, PopupCategory};
use crate::services::{notify_popup_window, SettingsService, TerminalBackendState};
use cc_panes_core::services::{pending_approval, terminal_service::SessionStatus, TerminalBackend};
use cc_panes_core::utils::AppResult;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tracing::warn;

/// 多久看一次静音是否到点。
const MUTE_CHECK_INTERVAL: Duration = Duration::from_secs(5);

impl NotificationService {
    /// 静音中的「等你回答」：记下来，静音结束时还没处理就再提醒一次。
    pub(super) fn hold_if_muted(
        &self,
        app: &AppHandle,
        outgoing: &Outgoing<'_>,
        payload: &serde_json::Value,
    ) {
        let event = outgoing.event;
        let (Some(PopupCategory::Waiting), Some(session_id)) =
            (outgoing.category, event.session_id)
        else {
            return;
        };
        if !self.local_suppressed(app, event.session_id) {
            return;
        }
        if let Some(popup) = notify_popup_window::service(app) {
            popup.hold_muted(notify_popup_window::build_card(
                app,
                payload["id"].as_str().unwrap_or_default().to_string(),
                payload["timestamp"].as_u64().unwrap_or_default(),
                session_id,
                PopupCategory::Waiting,
                event.kind,
                event.title,
                outgoing.card_body,
                event.input_placeholder,
            ));
        }
    }

    /// 静音结束后补提醒：仍停在那儿等人的会话各出一张卡，已处理的不出。
    /// 通知历史里已经有这条，不再写一次。会查会话状态（可能经 daemon），不要在主线程调用。
    pub fn resurface_waiting(&self, app: &AppHandle) {
        let Some(popup) = notify_popup_window::service(app) else {
            return;
        };
        let cards = popup.take_unmuted(|session_id| notify_popup_window::is_muted(app, session_id));
        if cards.is_empty() {
            return;
        }
        let Some(settings) = app.try_state::<Arc<SettingsService>>() else {
            return;
        };
        let settings = settings.get_settings().notification;
        for card in cards {
            let wanted =
                settings.enabled && (card.kind != "waiting_input" || settings.on_waiting_input);
            if !wanted || !still_needs_answer(app, &card) {
                continue;
            }
            let Some(plan) = self.plan(
                app,
                &settings,
                settings.only_when_unfocused,
                Some(&card.session_id),
                Some(PopupCategory::Waiting),
            ) else {
                continue;
            };
            if plan.system {
                notify_popup_window::show_system_fallback(app, &card);
            }
            if plan.popup {
                notify_popup_window::present_card(app, card);
            }
        }
    }

    /// 静音到点没有事件，定时看一眼；没有攒着的卡片时只是查一次内存。
    pub fn start_mute_watcher(self: &Arc<Self>, app: &AppHandle) {
        let (service, app) = (self.clone(), app.clone());
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(MUTE_CHECK_INTERVAL).await;
                let (service, app) = (service.clone(), app.clone());
                let checked =
                    tauri::async_runtime::spawn_blocking(move || service.resurface_waiting(&app))
                        .await;
                if let Err(error) = checked {
                    warn!(%error, "checking muted sessions failed");
                }
            }
        });
    }
}

/// 查不到状态按还在等处理：漏掉一个审批比多提醒一次更糟。
fn still_needs_answer(app: &AppHandle, card: &PopupCard) -> bool {
    let Some(state) = app.try_state::<Arc<TerminalBackendState>>() else {
        return true;
    };
    still_waiting(state.backend().as_ref(), card).unwrap_or_else(|error| {
        warn!(%error, session_id = %card.session_id, "cannot tell whether the session still waits");
        true
    })
}

fn still_waiting(backend: &dyn TerminalBackend, card: &PopupCard) -> AppResult<bool> {
    let Some(info) = backend.get_session_status(&card.session_id)? else {
        return Ok(false);
    };
    match info.status {
        SessionStatus::WaitingInput => Ok(true),
        // AI 主动提问：问完这一轮就停在空闲。回答过的在开始下一轮时已经清掉。
        SessionStatus::Idle if card.kind != "waiting_input" => Ok(true),
        // 有的 CLI 状态不准，审批框还在屏幕上就还在等。
        _ => Ok(pending_approval::session_awaits_answer(backend, &card.session_id)? == Some(true)),
    }
}

#[cfg(test)]
#[path = "notification_resurface_tests.rs"]
mod tests;
