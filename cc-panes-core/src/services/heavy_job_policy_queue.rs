//! Per-session FIFO for blocking policy effects. Register before returning a
//! grant, so a fast release cannot overtake a slow status lookup/apply request.
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct PolicyQueue {
    runtime: Option<tokio::runtime::Handle>,
    tails: Mutex<HashMap<String, (u64, oneshot::Receiver<()>)>>,
    sequence: AtomicU64,
}

impl PolicyQueue {
    pub(super) fn on_runtime(runtime: tokio::runtime::Handle) -> Self {
        Self {
            runtime: Some(runtime),
            ..Default::default()
        }
    }

    pub(crate) fn enqueue(self: &Arc<Self>, session: &str, effect: impl FnOnce() + Send + 'static) {
        let session = session.to_string();
        let seq = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (complete, next) = oneshot::channel();
        let previous = self.tails.lock().insert(session.clone(), (seq, next));
        let queue = self.clone();
        self.runtime
            .clone()
            .unwrap_or_else(tokio::runtime::Handle::current)
            .spawn(async move {
                if let Some((_, previous)) = previous {
                    let _ = previous.await;
                }
                if let Err(error) = tokio::task::spawn_blocking(effect).await {
                    tracing::warn!(%error, "heavy job policy task failed");
                }
                // Remove only our tail; a newer queued operation must keep its barrier.
                let mut tails = queue.tails.lock();
                if tails.get(&session).is_some_and(|(tail, _)| *tail == seq) {
                    tails.remove(&session);
                }
                let _ = complete.send(());
            });
    }
}

#[cfg(test)]
#[path = "heavy_job_policy_queue_tests.rs"]
mod tests;
