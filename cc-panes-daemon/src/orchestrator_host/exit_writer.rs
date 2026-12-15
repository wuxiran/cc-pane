//! Exit delivery lives on the daemon runtime, independently of a hosting term
//! and of the lossy WS broadcast. No database handle survives in this queue.
use super::gate::InflightGate;
use cc_panes_core::services::{orchestration_write::relay_exit, TaskBindingService};
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::Notify;
use tracing::warn;

pub(crate) struct ExitWriter {
    runtime: Handle,
    gate: Arc<InflightGate>,
    bindings: Arc<TaskBindingService>,
}

impl ExitWriter {
    pub(crate) fn new(
        runtime: Handle,
        gate: Arc<InflightGate>,
        bindings: Arc<TaskBindingService>,
    ) -> Arc<Self> {
        Arc::new(Self {
            runtime,
            gate,
            bindings,
        })
    }
}

/// Most exits retained while no writer or desktop accepts them. Beyond this the
/// oldest is dropped with a warning: a daemon that never gets a usable host
/// must not grow without bound.
pub(crate) const MAX_RETAINED_EXITS: usize = 1024;
/// Successful lookups that found no binding before an exit is given up: very
/// short-lived sessions can exit before launch attaches the binding.
const MAX_MISSES: u32 = 8;
const FIRST_DELAY: Duration = Duration::from_millis(50);
/// Pacing of the retries that wait for a binding to appear.
const MAX_MISS_DELAY: Duration = Duration::from_secs(2);
/// Back-off ceiling while no host accepts exits (a new writer wakes it early).
const MAX_BLOCKED_DELAY: Duration = Duration::from_secs(10);

type AttemptFuture = Pin<Box<dyn Future<Output = Result<bool, String>> + Send>>;
/// One delivery attempt: `Ok(true)` delivered, `Ok(false)` no binding (yet),
/// `Err` no host accepted it.
type Attempt = Box<dyn Fn(&ExitQueue, String, i32) -> AttemptFuture + Send + Sync>;

struct Entry {
    code: i32,
    misses: u32,
    /// Arrival order, for dropping the oldest when full (`order` is rotated by
    /// failed attempts, so it is only the delivery order).
    seq: u64,
}

/// Retained exits; `order` is the order the drain tries them in.
#[derive(Default)]
struct Pending {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    next_seq: u64,
}

impl Pending {
    fn remove(&mut self, id: &str) {
        self.entries.remove(id);
        self.order.retain(|queued| queued != id);
    }
}

/// Exits are delivered by one drain task, one at a time, so neither memory nor
/// retry traffic grows with the number of exits seen while no host is usable.
pub(crate) struct ExitQueue {
    runtime: Handle,
    data_dir: PathBuf,
    writer: RwLock<Weak<ExitWriter>>,
    pending: Mutex<Pending>,
    /// A new exit arrived (wakes an idle or pacing drain).
    arrived: Notify,
    /// A writer was installed (wakes a drain that is backing off).
    installed: Notify,
    draining: AtomicBool,
    attempt: Attempt,
}

impl ExitQueue {
    pub(crate) fn new(data_dir: PathBuf) -> Arc<Self> {
        Self::with_attempt(
            data_dir,
            Box::new(|queue, session, code| {
                let writer = queue.writer.read().upgrade();
                let data_dir = queue.data_dir.clone();
                Box::pin(attempt(writer, data_dir, session, code))
            }),
        )
    }

    fn with_attempt(data_dir: PathBuf, attempt: Attempt) -> Arc<Self> {
        Arc::new(Self {
            runtime: Handle::current(),
            data_dir,
            writer: RwLock::default(),
            pending: Mutex::default(),
            arrived: Notify::new(),
            installed: Notify::new(),
            draining: AtomicBool::new(false),
            attempt,
        })
    }

    /// Point the queue at a term's writer and retry retained exits at once.
    pub(crate) fn install_writer(&self, writer: &Arc<ExitWriter>) {
        *self.writer.write() = Arc::downgrade(writer);
        self.installed.notify_one();
    }

    pub(crate) fn record(self: &Arc<Self>, session: &str, code: i32) {
        {
            let mut pending = self.pending.lock();
            if let Some(existing) = pending.entries.get_mut(session) {
                if code != -1 {
                    existing.code = code;
                }
                return;
            }
            if pending.entries.len() >= MAX_RETAINED_EXITS {
                let oldest = pending
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.seq)
                    .map(|(id, _)| id.clone());
                if let Some(oldest) = oldest {
                    pending.remove(&oldest);
                    warn!(
                        dropped = %oldest,
                        cap = MAX_RETAINED_EXITS,
                        "terminal exit queue full; dropped the oldest retained exit"
                    );
                }
            }
            let seq = pending.next_seq;
            pending.next_seq += 1;
            pending.order.push_back(session.to_owned());
            pending.entries.insert(
                session.to_owned(),
                Entry {
                    code,
                    misses: 0,
                    seq,
                },
            );
        }
        if !self.draining.swap(true, Ordering::AcqRel) {
            self.runtime.spawn(self.clone().drain());
        }
        self.arrived.notify_one();
    }

    async fn drain(self: Arc<Self>) {
        let mut delay = FIRST_DELAY;
        loop {
            let batch: Vec<(String, i32)> = {
                let pending = self.pending.lock();
                pending
                    .order
                    .iter()
                    .map(|id| (id.clone(), pending.entries[id].code))
                    .collect()
            };
            if batch.is_empty() {
                delay = FIRST_DELAY;
                self.arrived.notified().await;
                continue;
            }
            let mut blocked = false;
            for (id, code) in batch {
                match (self.attempt)(&self, id.clone(), code).await {
                    Ok(delivered) => {
                        if delivered {
                            delay = FIRST_DELAY;
                        }
                        self.settle(&id, code, delivered);
                    }
                    Err(error) => {
                        // No host accepts exits right now: the rest would fail the
                        // same way. Rotate so one bad exit cannot starve the others.
                        if delay == FIRST_DELAY {
                            warn!(session = %id, %error, "terminal exit retained for the next host");
                        }
                        let mut pending = self.pending.lock();
                        if pending.entries.contains_key(&id) {
                            pending.order.retain(|queued| queued != &id);
                            pending.order.push_back(id);
                        }
                        blocked = true;
                        break;
                    }
                }
            }
            if self.pending.lock().entries.is_empty() {
                continue;
            }
            if blocked {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = self.installed.notified() => {}
                }
                delay = (delay * 2).min(MAX_BLOCKED_DELAY);
            } else {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = self.arrived.notified() => {}
                }
                delay = (delay * 2).min(MAX_MISS_DELAY);
            }
        }
    }

    fn settle(&self, id: &str, code: i32, delivered: bool) {
        let mut pending = self.pending.lock();
        let Some(entry) = pending.entries.get_mut(id) else {
            return;
        };
        if !delivered {
            entry.misses += 1;
            if entry.misses < MAX_MISSES {
                return;
            }
        }
        // A newer code arrived meanwhile: deliver that one too.
        if entry.code == code {
            pending.remove(id);
        }
    }
}

async fn attempt(
    writer: Option<Arc<ExitWriter>>,
    data_dir: PathBuf,
    session: String,
    code: i32,
) -> Result<bool, String> {
    if let Some(writer) = writer {
        let guard = writer.gate.enter().ok_or("handover")?;
        let bindings = writer.bindings.clone();
        let write = writer.runtime.spawn_blocking(move || {
            let _guard = guard;
            bindings.record_terminal_exit(&session, code)
        });
        drop(writer);
        return write
            .await
            .map_err(|e| e.to_string())?
            .map(|binding| binding.is_some())
            .map_err(|e| e.to_string());
    }
    // The desktop may take over instead of the next daemon term. The same
    // S3 idempotent transition handles a concurrently delivered mirror event.
    relay_exit(&data_dir, session, code)
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator_control::OrchestratorControl;
    use std::collections::HashSet;
    use std::sync::atomic::AtomicUsize;

    /// An exit seen before any term installed a writer is buffered, not dropped.
    #[tokio::test]
    async fn exits_before_the_first_term_are_buffered() {
        let dir = tempfile::tempdir().unwrap();
        let control = OrchestratorControl::default();
        control.enable_exit_queue(dir.path());
        control.terminal_exit("early", 3);
        let queue = control.exits.get().expect("queue exists before any term");
        assert_eq!(
            queue.pending.lock().entries.get("early").map(|e| e.code),
            Some(3)
        );
    }

    struct FakeHost {
        up: AtomicBool,
        attempts: AtomicUsize,
        delivered: Mutex<HashSet<String>>,
    }

    fn queue_with(host: &Arc<FakeHost>) -> Arc<ExitQueue> {
        let host = host.clone();
        ExitQueue::with_attempt(
            PathBuf::new(),
            Box::new(move |_, session, _| {
                let host = host.clone();
                Box::pin(async move {
                    host.attempts.fetch_add(1, Ordering::SeqCst);
                    if !host.up.load(Ordering::SeqCst) {
                        return Err("no host".to_owned());
                    }
                    host.delivered.lock().insert(session);
                    Ok(true)
                })
            }),
        )
    }

    /// A long host absence with many distinct exits keeps at most the cap (the
    /// newest), retries with back-off from one task, and delivers every retained
    /// exit once a writer is back.
    #[tokio::test(start_paused = true)]
    async fn a_long_host_absence_is_bounded_and_retained_exits_are_delivered() {
        let host = Arc::new(FakeHost {
            up: AtomicBool::new(false),
            attempts: AtomicUsize::new(0),
            delivered: Mutex::default(),
        });
        let queue = queue_with(&host);
        let total = MAX_RETAINED_EXITS + 500;
        for i in 0..total {
            queue.record(&format!("s{i}"), 0);
            if i % 100 == 0 {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }
        // An hour without any host.
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(queue.pending.lock().entries.len(), MAX_RETAINED_EXITS);
        assert_eq!(queue.pending.lock().order.len(), MAX_RETAINED_EXITS);
        let attempts = host.attempts.load(Ordering::SeqCst);
        assert!(
            attempts < 1000,
            "retries back off instead of scaling with exits: {attempts}"
        );

        host.up.store(true, Ordering::SeqCst);
        queue.installed.notify_one();
        for _ in 0..100 {
            if queue.pending.lock().entries.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(queue.pending.lock().entries.is_empty(), "all delivered");
        let delivered = host.delivered.lock();
        assert_eq!(delivered.len(), MAX_RETAINED_EXITS);
        assert!(
            (total - MAX_RETAINED_EXITS..total).all(|i| delivered.contains(&format!("s{i}"))),
            "the newest exits were retained and delivered"
        );
    }
}
