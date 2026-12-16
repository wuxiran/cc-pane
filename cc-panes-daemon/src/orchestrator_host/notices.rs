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
#[path = "notices_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "notices_delivery_tests.rs"]
mod delivery_tests;
