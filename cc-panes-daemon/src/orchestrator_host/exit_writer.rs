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
use tokio::time::Instant;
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
/// Per-exit pacing of the lookups that wait for its binding to appear
/// (~0, 50, 150, 350 ms … then every 2 s), independent of other arrivals.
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
    /// When this exit may next be tried; misses push it out, so other arrivals
    /// waking the drain never spend its lookup budget early.
    next_at: Instant,
    miss_delay: Duration,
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
                    next_at: Instant::now(),
                    miss_delay: FIRST_DELAY,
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
        let _reset = DrainingReset(self.clone());
        // Host back-off: while set, no exit is tried until it passes or a writer
        // is installed. Misses (no binding yet) are paced per exit instead.
        let mut blocked_until: Option<Instant> = None;
        let mut blocked_delay = FIRST_DELAY;
        loop {
            let now = Instant::now();
            let (batch, next_at): (Vec<(String, i32)>, Option<Instant>) = {
                let pending = self.pending.lock();
                let batch = pending
                    .order
                    .iter()
                    .filter(|id| pending.entries[*id].next_at <= now)
                    .map(|id| (id.clone(), pending.entries[id].code))
                    .collect();
                let next_at = pending.entries.values().map(|e| e.next_at).min();
                (batch, next_at)
            };
            let Some(next_at) = next_at else {
                self.arrived.notified().await;
                continue;
            };
            if let Some(until) = blocked_until.filter(|until| *until > now) {
                tokio::select! {
                    _ = tokio::time::sleep_until(until) => {}
                    _ = self.installed.notified() => {}
                }
                blocked_until = None;
                continue;
            }
            if batch.is_empty() {
                tokio::select! {
                    _ = tokio::time::sleep_until(next_at) => {}
                    _ = self.arrived.notified() => {}
                }
                continue;
            }
            for (id, code) in batch {
                match (self.attempt)(&self, id.clone(), code).await {
                    Ok(delivered) => {
                        blocked_delay = FIRST_DELAY;
                        self.settle(&id, code, delivered);
                    }
                    Err(error) => {
                        // No host accepts exits right now: the rest would fail the
                        // same way. Rotate so one bad exit cannot starve the others;
                        // a host error spends no lookup budget.
                        if blocked_delay == FIRST_DELAY {
                            warn!(session = %id, %error, "terminal exit retained for the next host");
                        }
                        let mut pending = self.pending.lock();
                        if pending.entries.contains_key(&id) {
                            pending.order.retain(|queued| queued != &id);
                            pending.order.push_back(id);
                        }
                        blocked_until = Some(Instant::now() + blocked_delay);
                        blocked_delay = (blocked_delay * 2).min(MAX_BLOCKED_DELAY);
                        break;
                    }
                }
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
                entry.next_at = Instant::now() + entry.miss_delay;
                entry.miss_delay = (entry.miss_delay * 2).min(MAX_MISS_DELAY);
                return;
            }
        }
        // A newer code arrived meanwhile: deliver that one too (it stays
        // eligible now).
        if entry.code == code {
            pending.remove(id);
        }
    }
}

/// Lets the next [`ExitQueue::record`] start a new drain if this one ends
/// (a panic, or runtime shutdown), instead of leaving `draining` stuck.
struct DrainingReset(Arc<ExitQueue>);

impl Drop for DrainingReset {
    fn drop(&mut self) {
        self.0.draining.store(false, Ordering::Release);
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
#[path = "exit_writer_tests.rs"]
mod tests;
