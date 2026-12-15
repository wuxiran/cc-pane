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

use cc_panes_api::control::{ControlDownlink, OrchestratorEvent};
#[cfg(test)]
mod persistence_tests;
mod store;
use store::{Entry, Store};
const LIMIT: usize = 50;

#[derive(Default)]
pub(crate) struct DigestQueue(Mutex<Pending>);

#[derive(Default)]
struct Pending {
    items: VecDeque<Entry>,
    store: Option<Store>,
    flight: Option<Delivery>,
    delivered_approvals: VecDeque<String>,
}

struct Delivery {
    owner: u64,
    // Keep a fingerprint only, never the raw approval payload.
    fingerprint: String,
    batch: Vec<(String, u32, bool)>,
}

fn fingerprint(frame: &str) -> String {
    cc_panes_core::services::device_token_service::sha256_hex(frame)
}

fn approval(key: &str) -> bool {
    key.starts_with("workflow_approval:")
}

impl Pending {
    fn record(&mut self, key: String, title: &str) {
        let entry = Entry::new(NotificationDigest {
            dedupe_key: key,
            title: title.chars().take(160).collect(),
            body: None,
            count: 1,
            last_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        });
        if self.merge(entry) {
            self.persist();
        }
    }

    fn contains(&self, id: &str) -> bool {
        self.items.iter().any(|entry| entry.id == id)
    }

    fn merge(&mut self, mut entry: Entry) -> bool {
        if entry.is_approval() && self.delivered_approvals.contains(&entry.id) {
            return false;
        }
        if let Some(index) = self.items.iter().position(|item| item.id == entry.id) {
            if entry.is_approval() || entry.digest.dedupe_key.starts_with("exit:") {
                return false;
            }
            if let Some(previous) = self.items.remove(index) {
                entry.digest.count = entry.digest.count.saturating_add(previous.digest.count);
            }
        }
        if self.items.len() == LIMIT {
            if let Some(i) = self.items.iter().position(|item| !item.is_approval()) {
                self.items.remove(i);
            } else if entry.is_approval() {
                self.items.pop_front();
            } else {
                return false;
            }
        }
        self.items.push_back(entry);
        true
    }

    fn remember_approval(&mut self, id: String) {
        if self.delivered_approvals.contains(&id) {
            return;
        }
        if self.delivered_approvals.len() == LIMIT {
            self.delivered_approvals.pop_front();
        }
        self.delivered_approvals.push_back(id);
    }

    fn send(&mut self, providers: &UiProviderRegistry, notice: HostNotice) -> bool {
        // Wait for the retiring generation's last delivery confirmation before
        // replaying an approval that may already have been acknowledged.
        if self.awaiting_history() {
            return false;
        }
        let frame = ControlDownlink::OrchestratorEvent(OrchestratorEvent {
            event: HOST_NOTICE.into(),
            payload: serde_json::json!(notice),
        });
        let Some(owner) = providers.enqueue_notice(&frame) else {
            return false;
        };
        self.flight = Some(Delivery {
            owner,
            fingerprint: fingerprint(&frame.to_json()),
            batch: self
                .items
                .iter()
                .map(|entry| (entry.id.clone(), entry.digest.count, entry.is_approval()))
                .collect(),
        });
        true
    }

    fn flush(&mut self, providers: &UiProviderRegistry) {
        if self.flight.is_some() {
            return;
        }
        let Some(latest) = self
            .items
            .iter()
            .rev()
            .find(|item| item.is_approval())
            .or_else(|| self.items.back())
        else {
            return;
        };
        self.send(
            providers,
            HostNotice::Digest {
                count: self
                    .items
                    .iter()
                    .map(|item| u64::from(item.digest.count))
                    .sum(),
                latest: latest.digest.title.clone(),
            },
        );
    }
}

impl DigestQueue {
    pub(crate) fn snapshot(&self) -> Vec<NotificationDigest> {
        self.0
            .lock()
            .items
            .iter()
            .map(|e| e.digest.clone())
            .collect()
    }

    fn deliver(
        &self,
        providers: &UiProviderRegistry,
        notice: HostNotice,
        key: String,
        title: &str,
    ) -> bool {
        let mut pending = self.0.lock();
        let key: String = key.chars().take(256).collect();
        if approval(&key) {
            let id = fingerprint(&key);
            if pending.delivered_approvals.contains(&id) || pending.contains(&id) {
                return false;
            }
            let immediate = pending.items.is_empty() && pending.flight.is_none();
            pending.record(key, title);
            if immediate && pending.items.len() == 1 && pending.contains(&id) {
                return pending.send(providers, notice);
            }
            pending.flush(providers);
            return false;
        }
        if providers.host_event(HOST_NOTICE, serde_json::json!(notice), true) {
            return true;
        }
        pending.record(key, title);
        false
    }

    pub(crate) fn offline_exit(&self, providers: &UiProviderRegistry, session: &str) {
        self.offline(providers, format!("exit:{session}"), "Session exited");
    }

    pub(crate) fn offline_waiting(&self, providers: &UiProviderRegistry, session: &str) {
        self.offline(providers, format!("waiting:{session}"), "Waiting for input");
    }

    fn offline(&self, providers: &UiProviderRegistry, key: String, title: &str) {
        let mut pending = self.0.lock();
        let key: String = key.chars().take(256).collect();
        if providers.primary_instance().is_none() && !pending.contains(&fingerprint(&key)) {
            pending.record(key, title);
        }
    }

    pub(crate) fn flush(&self, providers: &UiProviderRegistry) {
        self.0.lock().flush(providers);
    }

    /// A successful enqueue only reserves the batch. Confirm the matching
    /// WebSocket write, retaining concurrent arrivals for the next digest.
    pub(crate) fn written(&self, conn: u64, frame: &str, providers: &UiProviderRegistry) {
        let mut pending = self.0.lock();
        if let Some(flight) = &pending.flight {
            if flight.owner != conn || flight.fingerprint != fingerprint(frame) {
                return;
            }
            let sent = pending.flight.take().expect("matching batch");
            for (id, count, is_approval) in sent.batch {
                if is_approval {
                    pending.remember_approval(id.clone());
                }
                if let Some(entry) = pending.items.iter_mut().find(|item| item.id == id) {
                    entry.digest.count = entry.digest.count.saturating_sub(count);
                }
            }
            pending.items.retain(|entry| entry.digest.count != 0);
            pending.persist();
        }
        // A previous attempt may have found the directed queue full.
        pending.flush(providers);
    }

    pub(crate) fn disconnected(&self, conn: u64, providers: &UiProviderRegistry) {
        let mut pending = self.0.lock();
        if pending
            .flight
            .as_ref()
            .is_some_and(|flight| flight.owner == conn)
        {
            pending.flight = None;
        }
        pending.flush(providers);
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
        let (queue, mut rx) = crate::ui_provider::DirectedQueue::channel(1, 4);
        let hello:cc_panes_api::control::UiProviderHello=serde_json::from_value(serde_json::json!({
            "instanceId":"desk","protocol":1,"capabilities":["ui_provider_v1","ui_call_handshake_v1","host_events_v1"],"appVersion":"test","orchestratorProtocol":1
        })).unwrap();
        control
            .providers()
            .register(1, &hello, &queue, &control.host_state())
            .unwrap();
        control.notices.flush(control.providers());
        assert_eq!(control.notices.snapshot().len(), 50);
        use futures_util::FutureExt;
        for _ in 0..2 {
            let frame = rx
                .next(control.providers())
                .now_or_never()
                .unwrap()
                .unwrap();
            control.notices.written(1, &frame, control.providers());
        }
        control.notices.offline_exit(control.providers(), "online");
        assert!(control.snapshot().pending_notifications.is_empty());
    }
}

#[cfg(test)]
mod delivery_tests {
    use super::*;
    use crate::ui_provider::{DirectedQueue, DirectedReceiver};
    use cc_panes_api::control::UiProviderHello;
    use futures_util::FutureExt;

    pub(super) fn desktop(
        control: &OrchestratorControl,
        conn: u64,
        capacity: usize,
    ) -> DirectedReceiver {
        let (queue, rx) = DirectedQueue::channel(conn, capacity);
        let hello:UiProviderHello=serde_json::from_value(serde_json::json!({
            "instanceId":format!("desk-{conn}"),"protocol":1,"capabilities":["ui_provider_v1","ui_call_handshake_v1","host_events_v1"],"appVersion":"test","orchestratorProtocol":1
        })).unwrap();
        control
            .providers()
            .register(conn, &hello, &queue, &control.host_state())
            .unwrap();
        rx
    }
    pub(super) fn next(rx: &mut DirectedReceiver, control: &OrchestratorControl) -> String {
        rx.next(control.providers())
            .now_or_never()
            .unwrap()
            .unwrap()
    }
    pub(super) fn ask(notifier: &DaemonNotifier) {
        let req=serde_json::from_value(serde_json::json!({
            "title":"Workflow approval needed","kind":"workflow_approval","dedupeKey":"workflow_approval:w:1","body":"private detail"
        })).unwrap();
        notifier.trigger(req).unwrap();
    }

    #[test]
    fn approval_is_summarized_once_after_failed_write_then_primary_promotion() {
        let control = Arc::new(OrchestratorControl::default());
        let notifier = DaemonNotifier(control.clone());
        let providers = control.providers();
        ask(&notifier);
        ask(&notifier);
        control.notices.offline_exit(providers, "one");
        notifier.session_exited("one", 0, None);
        let mut standby = desktop(&control, 1, 2);
        let mut active = desktop(&control, 2, 2);
        control.notices.flush(providers);
        let _welcome = next(&mut active, &control);
        let lost = next(&mut active, &control);
        assert!(!lost.contains("private detail"));
        providers.unregister(2);
        control.notices.disconnected(2, providers);
        let _welcome = next(&mut standby, &control);
        let replay = next(&mut standby, &control);
        assert_eq!(lost, replay);
        let Some(ControlDownlink::OrchestratorEvent(event)) =
            ControlDownlink::parse(&replay).unwrap()
        else {
            panic!("digest expected")
        };
        assert_eq!(event.payload["latest"], "Workflow approval needed");
        assert_eq!(event.payload["count"], 2);
        control.notices.written(2, &lost, providers);
        assert_eq!(control.notices.snapshot().len(), 2);
        control.notices.written(1, &replay, providers);
        ask(&notifier);
        assert!(control.notices.snapshot().is_empty());
        assert!(standby.next(providers).now_or_never().is_none());
    }

    #[test]
    fn full_queue_retries_only_after_room_and_preserves_new_arrivals() {
        let control = Arc::new(OrchestratorControl::default());
        let providers = control.providers();
        let notifier = DaemonNotifier(control.clone());
        control.notices.offline_waiting(providers, "s");
        let mut rx = desktop(&control, 1, 1);
        control.notices.flush(providers);
        let welcome = next(&mut rx, &control);
        control.notices.written(1, &welcome, providers);
        notifier.waiting_input("s", None);
        let first = next(&mut rx, &control);
        control.notices.written(1, &first, providers);
        assert_eq!(control.notices.snapshot()[0].count, 1);
        let second = next(&mut rx, &control);
        control.notices.written(1, &second, providers);
        assert!(control.notices.snapshot().is_empty());
    }
}
