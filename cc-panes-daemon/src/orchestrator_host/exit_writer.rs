//! Exit delivery lives on the daemon runtime, independently of a hosting term
//! and of the lossy WS broadcast. No database handle survives in this queue.
use super::gate::InflightGate;
use cc_panes_core::services::{orchestration_write::relay_exit, TaskBindingService};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Handle;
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

pub(crate) struct ExitQueue {
    runtime: Handle,
    data_dir: PathBuf,
    pub(super) writer: RwLock<Weak<ExitWriter>>,
    pending: Mutex<HashMap<String, i32>>,
}

impl ExitQueue {
    pub(crate) fn new(data_dir: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            runtime: Handle::current(),
            data_dir,
            writer: RwLock::default(),
            pending: Mutex::default(),
        })
    }

    pub(crate) fn record(self: &Arc<Self>, session: &str, code: i32) {
        let mut pending = self.pending.lock();
        if let Some(existing) = pending.get_mut(session) {
            if code != -1 {
                *existing = code;
            }
            return;
        }
        let id = session.to_owned();
        pending.insert(id.clone(), code);
        self.runtime.spawn(self.clone().deliver(id));
    }

    async fn deliver(self: Arc<Self>, id: String) {
        let mut misses = 0;
        let mut delay = Duration::from_millis(50);
        loop {
            let code = self.pending.lock()[&id];
            let done = match self.attempt(&id, code).await {
                Ok(true) => true,
                // Very short-lived sessions can exit before launch attaches the
                // binding. Only count successful lookups, not a handover gap.
                Ok(false) => {
                    misses += 1;
                    misses >= 8
                }
                Err(error) => {
                    if delay == Duration::from_millis(50) {
                        warn!(session = %id, %error, "terminal exit retained for the next host");
                    }
                    false
                }
            };
            if done {
                let mut pending = self.pending.lock();
                if pending.get(&id) == Some(&code) {
                    pending.remove(&id);
                    return;
                }
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(2));
        }
    }

    async fn attempt(&self, session: &str, code: i32) -> Result<bool, String> {
        let local = self.writer.read().upgrade();
        if let Some(writer) = local {
            let guard = writer.gate.enter().ok_or("handover")?;
            let bindings = writer.bindings.clone();
            let id = session.to_owned();
            let write = writer.runtime.spawn_blocking(move || {
                let _guard = guard;
                bindings.record_terminal_exit(&id, code)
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
        relay_exit(&self.data_dir, session.to_owned(), code)
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use crate::orchestrator_control::OrchestratorControl;

    /// An exit seen before any term installed a writer is buffered, not dropped.
    #[tokio::test]
    async fn exits_before_the_first_term_are_buffered() {
        let dir = tempfile::tempdir().unwrap();
        let control = OrchestratorControl::default();
        control.enable_exit_queue(dir.path());
        control.terminal_exit("early", 3);
        let queue = control.exits.get().expect("queue exists before any term");
        assert_eq!(queue.pending.lock().get("early"), Some(&3));
    }
}
