//! Desktop delivery is best effort. Retain a bounded digest while no provider is
//! available, never executable actions or input prompts.
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{orchestrator_control::OrchestratorControl, ui_provider::UiProviderRegistry};
use cc_panes_api::control::NotificationDigest;
use cc_panes_orchestrator::notification::{
    HostNotice, NotificationRequest, NotificationTriggerResult, HOST_NOTICE,
};
use cc_panes_orchestrator::service::ports::OrchestratorNotifier;
use parking_lot::Mutex;

#[derive(Default)]
pub(crate) struct DigestQueue(Mutex<VecDeque<NotificationDigest>>);

impl DigestQueue {
    pub(crate) fn snapshot(&self) -> Vec<NotificationDigest> {
        self.0.lock().iter().cloned().collect()
    }

    fn deliver(
        &self,
        providers: &UiProviderRegistry,
        notice: HostNotice,
        key: String,
        title: &str,
    ) -> bool {
        let mut queue = self.0.lock();
        if providers.host_event(HOST_NOTICE, serde_json::json!(notice), true) {
            return true;
        }
        Self::record(&mut queue, key, title);
        false
    }

    /// Natural PTY exits already use the live terminal notifier. Only remember the
    /// exit for an absent desktop, and never duplicate a preceding session-end hook.
    pub(crate) fn offline_exit(&self, providers: &UiProviderRegistry, session: &str) {
        let mut queue = self.0.lock();
        let key = format!("exit:{session}");
        if providers.primary_instance().is_none()
            && !queue.iter().any(|item| item.dedupe_key == key)
        {
            Self::record(&mut queue, key, "Session exited");
        }
    }

    fn record(queue: &mut VecDeque<NotificationDigest>, key: String, title: &str) {
        let key: String = key.chars().take(256).collect();
        let count = queue
            .iter()
            .position(|item| item.dedupe_key == key)
            .and_then(|i| queue.remove(i))
            .map_or(1, |old| old.count.saturating_add(1));
        if queue.len() == 50 {
            queue.pop_front();
        }
        queue.push_back(NotificationDigest {
            dedupe_key: key,
            title: title.chars().take(160).collect(),
            body: None,
            count,
            last_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        });
    }

    pub(crate) fn flush(&self, providers: &UiProviderRegistry) {
        let mut queue = self.0.lock();
        let Some(last) = queue.back() else {
            return;
        };
        let digest = HostNotice::Digest {
            count: queue.iter().map(|item| u64::from(item.count)).sum(),
            latest: last.title.clone(),
        };
        if providers.host_event(HOST_NOTICE, serde_json::json!(digest), true) {
            queue.clear();
        }
    }
}

pub(super) struct DaemonNotifier(pub Arc<OrchestratorControl>);

impl DaemonNotifier {
    fn notify(&self, notice: HostNotice, key: String, title: &str) -> bool {
        self.0
            .notices
            .deliver(self.0.providers(), notice, key, title)
    }
}

impl OrchestratorNotifier for DaemonNotifier {
    fn trigger(&self, request: NotificationRequest) -> Result<NotificationTriggerResult, String> {
        if request.kind.trim().is_empty() {
            return Err("Notification kind cannot be empty".into());
        }
        if request.title.trim().is_empty()
            && request
                .body
                .as_deref()
                .is_none_or(|body| body.trim().is_empty())
        {
            return Err("Notification title or body is required".into());
        }
        let key = request
            .dedupe_key
            .clone()
            .unwrap_or_else(|| format!("{}:{}", request.kind, request.title));
        let title = if request.title.trim().is_empty() {
            request.kind.clone()
        } else {
            request.title.clone()
        };
        Ok(if self.notify(HostNotice::Request(request), key, &title) {
            NotificationTriggerResult::sent()
        } else {
            NotificationTriggerResult::skipped("queued_for_desktop")
        })
    }

    fn turn_end(&self, id: &str, seq: u64, summary: Option<&str>, group: Option<String>) {
        self.notify(
            HostNotice::TurnEnd {
                session: id.into(),
                seq,
                summary: summary.map(str::to_owned),
                group,
            },
            format!("turn:{id}"),
            "Turn completed",
        );
    }
    fn waiting_input(&self, id: &str, group: Option<String>) {
        self.notify(
            HostNotice::Waiting {
                session: id.into(),
                group,
            },
            format!("waiting:{id}"),
            "Waiting for input",
        );
    }
    fn error(&self, id: &str, error: Option<&str>, group: Option<String>) {
        self.notify(
            HostNotice::Error {
                session: id.into(),
                error: error.map(str::to_owned),
                group,
            },
            format!("error:{id}"),
            "Session error",
        );
    }
    fn session_exited(&self, id: &str, exit: i32, group: Option<String>) {
        self.notify(
            HostNotice::Exited {
                session: id.into(),
                exit,
                group,
            },
            format!("exit:{id}"),
            "Session exited",
        );
    }
    fn slow_tool(
        &self,
        session: &str,
        tool: &str,
        id: Option<&str>,
        seconds: u64,
        group: Option<String>,
    ) {
        self.notify(
            HostNotice::Slow {
                session: session.into(),
                tool: tool.into(),
                id: id.map(str::to_owned),
                seconds,
                group,
            },
            format!("slow:{session}"),
            "Long-running tool",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_notifications_are_bounded_and_aggregate_by_key() {
        let control = Arc::new(OrchestratorControl::default());
        let notifier = DaemonNotifier(control.clone());
        control.notices.offline_exit(control.providers(), "short");
        control.notices.offline_exit(control.providers(), "short");
        assert_eq!(control.snapshot().pending_notifications[0].count, 1);
        for i in 0..70 {
            notifier.waiting_input(&i.to_string(), None);
        }
        notifier.waiting_input("21", None);
        let pending = control.snapshot().pending_notifications;
        assert_eq!(pending.len(), 50);
        assert_eq!(pending[0].dedupe_key, "waiting:20");
        assert_eq!(pending[49].count, 2);
        let (queue, _rx) = crate::ui_provider::DirectedQueue::channel(1, 4);
        let hello:cc_panes_api::control::UiProviderHello=serde_json::from_value(serde_json::json!({
            "instanceId":"desk","protocol":1,"capabilities":["ui_provider_v1","ui_call_handshake_v1","host_events_v1"],"appVersion":"test","orchestratorProtocol":1
        })).unwrap();
        control
            .providers()
            .register(1, &hello, &queue, &control.host_state())
            .unwrap();
        control.notices.flush(control.providers());
        control.notices.offline_exit(control.providers(), "online");
        assert!(control.snapshot().pending_notifications.is_empty());
    }
}
