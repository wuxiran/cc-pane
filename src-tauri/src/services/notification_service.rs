use super::notification_preferences::{now_ms, NotificationPreferenceService};
use super::notify_popup_service::{
    self, AttentionState, DeliveryInput, DeliveryPlan, PopupCategory,
};
use super::notify_popup_window;
use crate::services::{SettingsService, TaskBindingService, TurnNotifyRegistry};
use cc_panes_core::models::settings::{NotificationCompleteAction, NotificationSettings};
use cc_panes_core::services::pending_approval;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tracing::{info, warn};

/// 静音结束后给仍在等人的会话补一次提醒。
#[path = "notification_resurface.rs"]
mod resurface;

// DTO 在 cc-panes-orchestrator（docs/123 S6：`OrchestratorNotifier` 端口宿主无关）。
pub use cc_panes_orchestrator::notification::{NotificationRequest, NotificationTriggerResult};

/// 「任务完成」里 AI 回复预览的长度（字符）：系统通知 / 通知历史，与可展开的卡片。
const TURN_SUMMARY_CHARS: usize = 160;
const TURN_CARD_CHARS: usize = 600;

/// 收到「等输入」信号后，过多久再读屏幕上的问题。
const WAITING_PROMPT_SETTLE: Duration = Duration::from_millis(400);

/// 会话此刻停在什么问题上（审批框 / 更新菜单）；认不出来或读不到画面返回 None。
fn waiting_prompt(app: &AppHandle, session_id: &str) -> Option<String> {
    let backend = app
        .try_state::<Arc<crate::services::TerminalBackendState>>()?
        .backend();
    let output = backend
        .get_session_output(session_id, pending_approval::APPROVAL_SCAN_LINES)
        .ok()?;
    pending_approval::describe_waiting_prompt(&output.lines)
}

#[derive(Debug, Clone)]
struct PreparedNotificationRequest {
    kind: String,
    title: String,
    body: Option<String>,
    source: Option<String>,
    scope: Option<String>,
    dedupe_key: Option<String>,
    group_key: Option<String>,
    only_when_unfocused: Option<bool>,
    metadata: Option<serde_json::Value>,
    session_id: Option<String>,
    requires_input: Option<bool>,
    input_placeholder: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
struct NotificationSentEvent<'a> {
    kind: &'a str,
    title: &'a str,
    body: Option<&'a str>,
    source: Option<&'a str>,
    scope: Option<&'a str>,
    dedupe_key: Option<&'a str>,
    group_key: Option<&'a str>,
    metadata: Option<&'a serde_json::Value>,
    session_id: Option<&'a str>,
    requires_input: Option<bool>,
    input_placeholder: Option<&'a str>,
}

/// 待投递的一条通知：历史事件 + 卡片分类 + 卡片正文（只放真实内容）。
struct Outgoing<'a> {
    event: NotificationSentEvent<'a>,
    category: Option<PopupCategory>,
    card_body: Option<&'a str>,
}

/// 内置会话通知（状态机 / PTY 推断）的公共参数。
struct SessionNotice<'a> {
    kind: &'a str,
    title: &'a str,
    body: &'a str,
    source: &'a str,
    dedupe_key: String,
    session_id: &'a str,
    group_key: Option<String>,
    card_body: Option<&'a str>,
    /// true = 按会话可见性判断「盯着」；false = 旧口径（主窗口焦点）。
    session_scoped: bool,
}

/// 通知服务 - 管理显式触发的桌面通知与去重
pub struct NotificationService {
    recent_notifications: Mutex<HashMap<String, Instant>>,
    dedupe_secs: u64,
    /// 「本轮已富通知」标记注册表（与状态机 turn_end 兜底共享，见 turn_notify_registry.rs）
    turn_notify: Arc<TurnNotifyRegistry>,
}

impl NotificationService {
    pub fn new(turn_notify: Arc<TurnNotifyRegistry>) -> Self {
        Self {
            recent_notifications: Mutex::new(HashMap::new()),
            dedupe_secs: 10,
            turn_notify,
        }
    }

    pub fn trigger(
        &self,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        request: NotificationRequest,
    ) -> Result<NotificationTriggerResult, String> {
        let request = Self::normalize_request(request)?;
        let settings = settings_svc.get_settings().notification;
        if !settings.enabled {
            return Ok(NotificationTriggerResult::skipped("notifications_disabled"));
        }

        let only_when_unfocused = request
            .only_when_unfocused
            .unwrap_or(settings.only_when_unfocused);
        let session_id = request.session_id.as_deref();
        let category = session_id.and_then(|_| {
            notify_popup_service::classify_popup_category(&request.kind, request.requires_input)
        });
        let Some(plan) = self.plan(app, &settings, only_when_unfocused, session_id, category)
        else {
            return Ok(NotificationTriggerResult::skipped("window_focused"));
        };

        if let Some(ref dedupe_key) = request.dedupe_key {
            if !self.check_dedupe(dedupe_key) {
                return Ok(NotificationTriggerResult::skipped("deduped"));
            }
        }

        info!(
            kind = %request.kind,
            title = %request.title,
            source = request.source.as_deref().unwrap_or("unknown"),
            scope = request.scope.as_deref().unwrap_or("global"),
            metadata = request.metadata.as_ref().map(|m| m.to_string()).unwrap_or_default(),
            popup = plan.popup,
            "notification::trigger"
        );

        self.deliver(
            app,
            &settings,
            plan,
            Outgoing {
                event: NotificationSentEvent {
                    kind: &request.kind,
                    title: &request.title,
                    body: request.body.as_deref(),
                    source: request.source.as_deref(),
                    scope: request.scope.as_deref(),
                    dedupe_key: request.dedupe_key.as_deref(),
                    group_key: request.group_key.as_deref(),
                    metadata: request.metadata.as_ref(),
                    session_id,
                    requires_input: request.requires_input,
                    input_placeholder: request.input_placeholder.as_deref(),
                },
                category,
                // AI 主动通知的正文就是真实摘要 / 提问，原样进卡片。
                card_body: request.body.as_deref(),
            },
        )?;
        self.mark_turn_notify_if_applicable(&request.kind, session_id);
        Ok(NotificationTriggerResult::sent())
    }

    /// AI 富摘要通知（kind=turn_end + sessionId）实际送达后打「本轮已富通知」标记，
    /// 状态机 Idle 跃迁的桌面兜底据此跳过（orchestrator_service.rs 的 sync listener）。
    /// `im_forwarded` 本批恒 false：富通知尚未接 IM 转发（docs/88 批次2），
    /// IM 兜底因此不受此标记影响。
    fn mark_turn_notify_if_applicable(&self, kind: &str, session_id: Option<&str>) {
        if kind != "turn_end" {
            return;
        }
        if let Some(session_id) = session_id {
            self.turn_notify.mark(session_id, false);
        }
    }

    /// 会话退出通知。按旧口径只看主窗口焦点、不进卡片窗口：关标签杀 PTY 也会走到这里，
    /// 若按「会话不可见」判定，每关一个标签都会弹一张卡。
    pub fn notify_session_exited(
        &self,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        session_id: &str,
        exit_code: i32,
        group_key: Option<String>,
    ) {
        let settings = settings_svc.get_settings().notification;
        if !settings.enabled || !settings.on_exit {
            return;
        }
        let body = if exit_code == 0 {
            "Session exited normally"
        } else {
            "Session exited with an error"
        };
        self.notify_session(
            app,
            &settings,
            SessionNotice {
                kind: "session_exited",
                title: "Session Exited",
                body,
                source: "terminal",
                dedupe_key: format!("session_exit:{session_id}"),
                session_id,
                group_key,
                card_body: None,
                session_scoped: false,
            },
        );
    }

    /// 等待输入通知。正文是屏幕上正在问的那句话，要读一次会话画面（可能经 daemon 的
    /// 阻塞请求），而调用方是状态机 / 读线程的同步回调，所以放到单独线程里做。
    pub fn notify_waiting_input(
        self: &Arc<Self>,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        session_id: &str,
        group_key: Option<String>,
    ) {
        let (service, task_app, task_settings, sid, group) = (
            self.clone(),
            app.clone(),
            settings_svc.clone(),
            session_id.to_string(),
            group_key.clone(),
        );
        let spawned = std::thread::Builder::new()
            .name("waiting-notice".into())
            .spawn(move || {
                // 状态信号常比对话框先到一步，等画面画完再读。
                std::thread::sleep(WAITING_PROMPT_SETTLE);
                let detail = waiting_prompt(&task_app, &sid);
                service.deliver_waiting_input(
                    &task_app,
                    &task_settings,
                    &sid,
                    group,
                    detail.as_deref(),
                );
            });
        if let Err(error) = spawned {
            warn!(%error, "waiting-input prompt thread failed to start; notifying without the prompt");
            self.deliver_waiting_input(app, settings_svc, session_id, group_key, None);
        }
    }

    fn deliver_waiting_input(
        &self,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        session_id: &str,
        group_key: Option<String>,
        detail: Option<&str>,
    ) {
        let settings = settings_svc.get_settings().notification;
        if !settings.enabled || !settings.on_waiting_input {
            return;
        }
        self.notify_session(
            app,
            &settings,
            SessionNotice {
                kind: "waiting_input",
                title: "Action Required",
                body: detail.unwrap_or("Terminal is waiting for input confirmation"),
                source: "terminal",
                dedupe_key: format!("session_waiting_input:{session_id}"),
                session_id,
                group_key,
                // 读不到具体问题时只有内置占位文案，卡片不显示正文。
                card_body: detail,
                session_scoped: true,
            },
        );
    }

    /// 清理与该会话相关的去重记录
    pub fn cleanup_session(&self, session_id: &str) {
        let mut map = self
            .recent_notifications
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.remove(&format!("session_exit:{session_id}"));
        map.remove(&format!("session_waiting_input:{session_id}"));
        drop(map);
        self.turn_notify.clear(session_id);
    }

    // ============ 阶段 2.6：hook 状态机驱动的新通知 ============
    //
    // 这三个方法被 SessionStateMachine 在状态跃迁时调用：
    //   - notify_turn_end → TurnEnd（→ Idle）："✅ 完成"
    //   - notify_error    → Error 跃迁："❗ <error_type>"
    //   - notify_slow_tool→ ToolRunning ≥ 60s（由 2.7 长工具 timer 调用）
    //
    // 通用规则：尊重 settings.enabled / only_when_unfocused / dedupe。
    // 「完成」由独立的 on_complete 开关控制（旧版复用 on_waiting_input，
    // 旧配置缺字段时沿用其值，见 notification_settings.rs）；出错归 on_exit
    // （「退出 / 出错」同属异常结束）；长工具仍挂在 on_waiting_input 下。

    pub fn notify_turn_end(
        &self,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        session_id: &str,
        turn_seq: u64,
        summary: Option<&str>,
        group_key: Option<String>,
    ) {
        let settings = settings_svc.get_settings().notification;
        if !settings.enabled || !settings.on_complete {
            return;
        }
        // 系统通知和历史只放一小段；卡片能展开，多放一些。
        let preview = |max| {
            summary.and_then(|s| cc_panes_core::services::workbench::digest::plain_preview(s, max))
        };
        let summary = preview(TURN_SUMMARY_CHARS);
        let card_summary = preview(TURN_CARD_CHARS);
        self.notify_session(
            app,
            &settings,
            SessionNotice {
                kind: "turn_end",
                title: "✅ Completed",
                body: summary.as_deref().unwrap_or("Claude finished this turn"),
                source: "hook",
                dedupe_key: format!("turn_end:{session_id}:{turn_seq}"),
                session_id,
                group_key,
                card_body: card_summary.as_deref(),
                session_scoped: true,
            },
        );
    }

    pub fn notify_error(
        &self,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        session_id: &str,
        error_type: Option<&str>,
        group_key: Option<String>,
    ) {
        let settings = settings_svc.get_settings().notification;
        if !settings.enabled || !settings.on_exit {
            return;
        }
        let etype = error_type.unwrap_or("unknown");
        let body = format!("Error: {}", etype);
        self.notify_session(
            app,
            &settings,
            SessionNotice {
                kind: "error",
                title: "❗ Error",
                body: &body,
                source: "hook",
                dedupe_key: format!("error:{session_id}:{etype}"),
                session_id,
                group_key,
                card_body: Some(&body),
                session_scoped: true,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn notify_slow_tool(
        &self,
        app: &AppHandle,
        settings_svc: &Arc<SettingsService>,
        session_id: &str,
        tool_name: &str,
        tool_use_id: Option<&str>,
        seconds: u64,
        group_key: Option<String>,
    ) {
        let settings = settings_svc.get_settings().notification;
        if !settings.enabled || !settings.on_waiting_input {
            return;
        }
        let suffix = tool_use_id.unwrap_or("none");
        let body = format!("{} has been running for {}s", tool_name, seconds);
        self.notify_session(
            app,
            &settings,
            SessionNotice {
                kind: "slow_tool",
                title: "⏱ Tool Running",
                body: &body,
                source: "hook",
                dedupe_key: format!("slow:{session_id}:{suffix}"),
                session_id,
                group_key,
                card_body: None,
                session_scoped: true,
            },
        );
    }

    /// 内置会话通知的公共流程：投递决策 → 任务静音 → 去重 → 投递。
    /// 顺序与旧实现一致：被「盯着」挡下的不占用去重窗口。
    fn notify_session(
        &self,
        app: &AppHandle,
        settings: &NotificationSettings,
        notice: SessionNotice<'_>,
    ) {
        let category = notify_popup_service::classify_popup_category(notice.kind, None);
        let attention_session = notice.session_scoped.then_some(notice.session_id);
        let plan = if notice.session_scoped {
            self.plan(
                app,
                settings,
                settings.only_when_unfocused,
                attention_session,
                category,
            )
        } else {
            self.plan_main_window_only(app, settings)
        };
        let Some(plan) = plan else {
            return;
        };
        if self.is_task_muted(app, notice.session_id) {
            return;
        }
        if !self.check_dedupe(&notice.dedupe_key) {
            return;
        }
        let _ = self.deliver(
            app,
            settings,
            plan,
            Outgoing {
                event: NotificationSentEvent {
                    kind: notice.kind,
                    title: notice.title,
                    body: Some(notice.body),
                    source: Some(notice.source),
                    scope: Some("session"),
                    dedupe_key: Some(&notice.dedupe_key),
                    group_key: notice.group_key.as_deref(),
                    session_id: Some(notice.session_id),
                    ..Default::default()
                },
                category,
                card_body: notice.card_body,
            },
        );
    }

    /// 投递决策（见 notify_popup_service::plan_delivery）。`session_id` 为 None 时
    /// 退回旧口径：只看主窗口是否聚焦。
    fn plan(
        &self,
        app: &AppHandle,
        settings: &NotificationSettings,
        only_when_unfocused: bool,
        session_id: Option<&str>,
        category: Option<PopupCategory>,
    ) -> Option<DeliveryPlan> {
        let session_watched =
            session_id.is_some_and(|sid| notify_popup_window::is_session_watched(app, sid));
        let popup_eligible = category.is_some()
            && session_id.is_some()
            && notify_popup_window::popup_supported(app)
            && !self.local_suppressed(app, session_id);
        notify_popup_service::plan_delivery(DeliveryInput {
            delivery: settings.delivery,
            only_when_unfocused,
            popup_eligible,
            session_scoped: session_id.is_some(),
            attention: AttentionState {
                main_focused: self.is_window_focused(app),
                session_watched,
            },
        })
    }

    /// 旧口径（主窗口聚焦即跳过、只走系统通知）——会话退出用。
    fn plan_main_window_only(
        &self,
        app: &AppHandle,
        settings: &NotificationSettings,
    ) -> Option<DeliveryPlan> {
        notify_popup_service::plan_delivery(DeliveryInput {
            delivery: settings.delivery,
            only_when_unfocused: settings.only_when_unfocused,
            popup_eligible: false,
            session_scoped: false,
            attention: AttentionState {
                main_focused: self.is_window_focused(app),
                session_watched: false,
            },
        })
    }

    /// 按计划投递：系统通知 / 卡片窗口（或完成时直接弹出终端）/ 通知历史事件。
    /// 卡片接手的通知在 payload 里带 `popupDelivered`，主窗口据此不再重复弹窗内 toast。
    fn deliver(
        &self,
        app: &AppHandle,
        settings: &NotificationSettings,
        plan: DeliveryPlan,
        outgoing: Outgoing<'_>,
    ) -> Result<(), String> {
        let event = outgoing.event;
        if plan.system {
            let shown = self.send_notification(app, event.title, event.body, event.session_id);
            // 卡片也没接手时，系统通知失败沿用旧语义：报错且不进历史。
            if let Err(error) = shown {
                if !plan.popup {
                    return Err(error);
                }
                warn!(%error, "system notification failed; popup card still delivered");
            }
        }
        let mut payload = build_notification_sent_payload(event);
        if plan.popup {
            if let (Some(category), Some(session_id)) = (outgoing.category, event.session_id) {
                let card = notify_popup_window::build_card(
                    app,
                    payload["id"].as_str().unwrap_or_default().to_string(),
                    payload["timestamp"].as_u64().unwrap_or_default(),
                    session_id,
                    category,
                    event.kind,
                    event.title,
                    outgoing.card_body,
                    event.input_placeholder,
                );
                if category == PopupCategory::Completed
                    && settings.complete_action == NotificationCompleteAction::PopOutTerminal
                {
                    notify_popup_window::request_auto_pop_out(app, card);
                } else {
                    notify_popup_window::present_card(app, card);
                }
            }
            payload["popupDelivered"] = true.into();
        }
        self.hold_if_muted(app, &outgoing, &payload);
        self.emit_notification_payload(app, event.session_id, payload);
        Ok(())
    }

    fn normalize_request(
        request: NotificationRequest,
    ) -> Result<PreparedNotificationRequest, String> {
        let kind = request.kind.trim();
        if kind.is_empty() {
            return Err("Notification kind cannot be empty".to_string());
        }

        let title = request.title.trim();
        let body = request
            .body
            .map(|body| body.trim().to_string())
            .filter(|body| !body.is_empty());

        if title.is_empty() && body.is_none() {
            return Err("Notification title or body is required".to_string());
        }

        let title = if title.is_empty() {
            kind.to_string()
        } else {
            title.to_string()
        };

        Ok(PreparedNotificationRequest {
            kind: kind.to_string(),
            title,
            body,
            source: request
                .source
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            scope: request
                .scope
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            dedupe_key: request
                .dedupe_key
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            group_key: request
                .group_key
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            only_when_unfocused: request.only_when_unfocused,
            metadata: request.metadata,
            session_id: request
                .session_id
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            requires_input: request.requires_input,
            input_placeholder: request
                .input_placeholder
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
        })
    }

    fn is_window_focused(&self, app: &AppHandle) -> bool {
        app.get_webview_window("main")
            .and_then(|window| window.is_focused().ok())
            .unwrap_or(false)
    }

    fn check_dedupe(&self, dedupe_key: &str) -> bool {
        let mut map = self
            .recent_notifications
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(last) = map.get(dedupe_key) {
            if last.elapsed().as_secs() < self.dedupe_secs {
                return false;
            }
        }
        map.insert(dedupe_key.to_string(), Instant::now());
        true
    }

    fn is_task_muted(&self, app: &AppHandle, session_id: &str) -> bool {
        let Some(task_binding_service) = app.try_state::<Arc<TaskBindingService>>() else {
            return false;
        };

        match task_binding_service.find_by_session_id(session_id) {
            Ok(Some(binding)) => task_metadata_muted(&binding.metadata),
            Ok(None) => false,
            Err(error) => {
                warn!(
                    session_id = %session_id,
                    err = %error,
                    "Failed to load TaskBinding notification metadata; continuing notification"
                );
                false
            }
        }
    }

    fn send_notification(
        &self,
        app: &AppHandle,
        title: &str,
        body: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<(), String> {
        if self.local_suppressed(app, session_id) {
            return Ok(());
        }
        let mut builder = app.notification().builder().title(title);
        if let Some(body) = body {
            builder = builder.body(body);
        }
        builder
            .show()
            .map_err(|e| format!("Failed to show desktop notification: {}", e))
    }

    fn local_suppressed(&self, app: &AppHandle, session_id: Option<&str>) -> bool {
        app.try_state::<Arc<NotificationPreferenceService>>()
            .is_some_and(|service| service.snoozed(session_id, now_ms()))
    }

    /// 应用内提示音是否全局静音。前端在 `notification-sent` 里播放提示音，
    /// 与 `localSuppressed` 并列随 payload 下发（见 useAppLifecycleEarly.ts）。
    fn sound_muted(&self, app: &AppHandle) -> bool {
        app.try_state::<Arc<NotificationPreferenceService>>()
            .is_some_and(|service| service.sound_muted())
    }

    fn emit_notification_payload(
        &self,
        app: &AppHandle,
        session_id: Option<&str>,
        mut payload: serde_json::Value,
    ) {
        payload["localSuppressed"] = self.local_suppressed(app, session_id).into();
        payload["soundMuted"] = self.sound_muted(app).into();
        if let Err(error) = app.emit("notification-sent", payload) {
            warn!(%error, "Failed to deliver notification history event");
        }
    }
}

/// 前端 useNotificationStore 消费的完整 payload。
/// id/timestamp 由后端生成，前端不再自造（否则跨窗口同一条通知 id 不一致）。
fn build_notification_sent_payload(event: NotificationSentEvent<'_>) -> serde_json::Value {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    serde_json::json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "timestamp": timestamp_ms,
        "kind": event.kind,
        "title": event.title,
        "body": event.body,
        "source": event.source,
        "scope": event.scope,
        "dedupeKey": event.dedupe_key,
        "groupKey": event.group_key,
        "metadata": event.metadata,
        "sessionId": event.session_id,
        "requiresInput": event.requires_input,
        "inputPlaceholder": event.input_placeholder,
    })
}

fn task_metadata_muted(metadata: &Option<serde_json::Value>) -> bool {
    metadata
        .as_ref()
        .and_then(|metadata| metadata.get("ui"))
        .and_then(|ui| ui.get("muted"))
        .and_then(|muted| muted.as_bool())
        == Some(true)
}

impl Default for NotificationService {
    fn default() -> Self {
        Self::new(Arc::new(TurnNotifyRegistry::new()))
    }
}

#[cfg(test)]
#[path = "notification_service_tests.rs"]
mod tests;
