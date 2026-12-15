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
    if let Some(path) = hook.payload.get("transcript_path").and_then(Value::as_str) {
        if let Some(index) = app.try_state::<Arc<SessionIndexService>>() {
            index.inner().learn_transcript_path(path);
        }
    }
    let (_, to) = orch.session_state_machine().on_mirrored_event(
        &hook.session_id,
        &event,
        hook.task_binding_id,
        &hook.payload,
    );
    if to.is_busy() {
        if let Some(turns) = app.try_state::<Arc<TurnNotifyRegistry>>() {
            turns.clear(&hook.session_id);
        }
    }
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
            if !app
                .try_state::<Arc<TurnNotifyRegistry>>()
                .is_some_and(|turns| turns.is_marked(&session).is_some())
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
