//! Native control callbacks only. Raw hook payloads are never forwarded to a WebView.
use std::sync::Arc;

use cc_panes_core::services::{
    session_state_machine::parse_cc_pane_event_name, SessionIndexService, SettingsService,
};
use cc_panes_orchestrator::notification::{HookObservation, HostNotice};
use cc_panes_orchestrator::service::ports::OrchestratorNotifier;
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::services::{
    orchestrator_service::ports::TauriNotifier, HeavyCommandRecorder, NotificationService,
    OrchestratorService, TurnNotifyRegistry,
};

pub(super) fn observe_hook(app: &AppHandle, value: Value) {
    let Ok(hook) = serde_json::from_value::<HookObservation>(value) else {
        return;
    };
    let Some(event) = parse_cc_pane_event_name(&hook.event) else {
        return;
    };
    let Some(orch) = app.try_state::<Arc<OrchestratorService>>() else {
        return;
    };
    if let Some(recorder) = app.try_state::<Arc<HeavyCommandRecorder>>() {
        recorder.record_hook_event(&hook.session_id, &event, &hook.payload);
    }
    let turn = match (
        app.try_state::<Arc<cc_cli_adapters::CliToolRegistry>>(),
        app.try_state::<Arc<crate::services::LaunchHistoryService>>(),
    ) {
        (Some(registry), Some(history)) => {
            crate::services::read_hook_turn(&registry, &history, &hook.session_id, &hook.payload)
        }
        _ => Default::default(),
    };
    if let Some(path) = turn.transcript_path.as_deref() {
        if let Some(index) = app.try_state::<Arc<SessionIndexService>>() {
            index.inner().learn_transcript_path(path);
        }
    }
    if let (
        cc_cli_adapters::CcPaneEvent::TurnEnd | cc_cli_adapters::CcPaneEvent::Error,
        Some(reply),
    ) = (&event, turn.last_reply.clone())
    {
        orch.session_state_machine()
            .note_last_reply(&hook.session_id, reply);
    }
    let (_, to) = orch.session_state_machine().on_mirrored_event(
        &hook.session_id,
        &event,
        hook.task_binding_id,
        &turn,
    );
    if to.is_busy() {
        if let Some(turns) = app.try_state::<Arc<TurnNotifyRegistry>>() {
            turns.clear(&hook.session_id);
        }
    }
}

/// PTY 在 daemon、编排在桌面时，CLI 自报的一轮开始 / 结束经 control 到这里。
/// 与 HTTP hook 重复的由状态机跨通道去重；hook 报过的 Error 不洗掉。
pub(super) fn observe_turn_signal(
    app: &AppHandle,
    session_id: &str,
    signal: cc_panes_core::events::TurnSignal,
) {
    use cc_panes_core::events::TurnSignal;
    use cc_panes_core::services::session_state_machine::{
        EventChannel, INTERRUPTED_KEY, PRESERVE_ERROR_KEY,
    };
    let Some(orch) = app.try_state::<Arc<OrchestratorService>>() else {
        return;
    };
    let event = match signal {
        TurnSignal::Started => cc_cli_adapters::CcPaneEvent::PromptBefore,
        TurnSignal::Ended | TurnSignal::Interrupted => cc_cli_adapters::CcPaneEvent::TurnEnd,
    };
    orch.session_state_machine().on_event_with_channel(
        session_id,
        &event,
        None,
        &serde_json::json!({
            "source": "osc",
            PRESERVE_ERROR_KEY: true,
            INTERRUPTED_KEY: signal == TurnSignal::Interrupted,
        }),
        EventChannel::Osc,
    );
}

pub(super) fn deliver_notice(app: &AppHandle, value: Value) {
    let Ok(notice) = serde_json::from_value::<HostNotice>(value) else {
        return;
    };
    let (Some(notifications), Some(settings)) = (
        app.try_state::<Arc<NotificationService>>(),
        app.try_state::<Arc<SettingsService>>(),
    ) else {
        return;
    };
    let notifier = TauriNotifier::new(
        app.clone(),
        notifications.inner().clone(),
        settings.inner().clone(),
    );
    match notice {
        HostNotice::Request(request) => {
            let _ = notifier.trigger(request);
        }
        HostNotice::TurnEnd {
            session,
            seq,
            summary,
            group,
        } => {
            if app
                .try_state::<Arc<TurnNotifyRegistry>>()
                .is_none_or(|turns| turns.is_marked(&session).is_none())
            {
                notifier.turn_end(&session, seq, summary.as_deref(), group);
            }
        }
        HostNotice::Waiting { session, group } => notifier.waiting_input(&session, group),
        HostNotice::Error {
            session,
            error,
            group,
        } => notifier.error(&session, error.as_deref(), group),
        HostNotice::Exited {
            session,
            exit,
            group,
        } => notifier.session_exited(&session, exit, group),
        HostNotice::Slow {
            session,
            tool,
            id,
            seconds,
            group,
        } => notifier.slow_tool(&session, &tool, id.as_deref(), seconds, group),
        HostNotice::Digest { count, latest } => {
            let request = cc_panes_orchestrator::notification::NotificationRequest {
                kind: "info".into(),
                title: format!("CC-Panes · {count}"),
                body: Some(latest),
                source: Some("daemon".into()),
                scope: None,
                dedupe_key: Some("host-notification-digest".into()),
                group_key: None,
                only_when_unfocused: None,
                metadata: None,
                session_id: None,
                requires_input: None,
                input_placeholder: None,
            };
            let _ = notifier.trigger(request);
        }
    }
}
