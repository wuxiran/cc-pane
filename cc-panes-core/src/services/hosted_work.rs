//! Admission shared by a daemon's idle shutdown and the non-PTY work it hosts
//! (ACP turns, bot mesh messages, automation runs).
//!
//! Work takes a [`WorkTicket`] *before* it acknowledges anything and holds it
//! until it completes. The shutdown decision ([`HostedWork::stop_if_idle`])
//! runs under the same lock as admission, so either the work is counted or it
//! is refused with a retryable error, never acknowledged and then dropped.
use crate::utils::{AppError, AppResult};
use parking_lot::Mutex;
use std::sync::Arc;

/// Retryable: the host is shutting down and admits no new work.
pub const HOST_STOPPING: &str = "HOST_STOPPING";

#[derive(Clone, Default)]
pub struct HostedWork(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    stopping: bool,
    inflight: usize,
}

/// Counts as in-flight work until dropped.
#[must_use]
pub struct WorkTicket(Arc<Mutex<State>>);

impl Drop for WorkTicket {
    fn drop(&mut self) {
        self.0.lock().inflight -= 1;
    }
}

impl HostedWork {
    pub fn admit(&self) -> AppResult<WorkTicket> {
        let mut state = self.0.lock();
        if state.stopping {
            return Err(AppError::coded(
                HOST_STOPPING,
                "The host is shutting down; retry shortly",
            ));
        }
        state.inflight += 1;
        Ok(WorkTicket(self.0.clone()))
    }

    /// Stop admitting when nothing is in flight and `idle()` agrees. `idle`
    /// runs under the admission lock: it must not block or admit work.
    pub fn stop_if_idle(&self, idle: impl FnOnce() -> bool) -> bool {
        let mut state = self.0.lock();
        if state.stopping || state.inflight != 0 || !idle() {
            return false;
        }
        state.stopping = true;
        true
    }

    pub fn inflight(&self) -> usize {
        self.0.lock().inflight
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Barrier};
    use std::time::Duration;

    fn spawn_thread<T: Send + 'static>(
        work: impl FnOnce() -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        std::thread::Builder::new().spawn(work).unwrap()
    }

    #[test]
    fn admitted_work_holds_off_stopping_until_its_ticket_drops() {
        let work = HostedWork::default();
        let ticket = work.admit().unwrap();
        assert!(!work.stop_if_idle(|| true));
        drop(ticket);
        assert!(work.stop_if_idle(|| true));
        assert_eq!(work.admit().err().unwrap().code(), Some(HOST_STOPPING));
    }

    #[test]
    fn admission_waits_for_a_shutdown_decision_in_progress() {
        let work = HostedWork::default();
        let deciding = Arc::new(Barrier::new(2));
        let (go, wait) = mpsc::channel::<()>();
        let stopper = {
            let (work, deciding) = (work.clone(), deciding.clone());
            spawn_thread(move || {
                work.stop_if_idle(|| {
                    deciding.wait();
                    wait.recv().unwrap();
                    true
                })
            })
        };
        deciding.wait();
        let admitter = {
            let work = work.clone();
            spawn_thread(move || work.admit().map(drop))
        };
        std::thread::sleep(Duration::from_millis(100));
        go.send(()).unwrap();
        assert!(stopper.join().unwrap());
        let refused = admitter.join().unwrap().unwrap_err();
        assert_eq!(refused.code(), Some(HOST_STOPPING));
        assert_eq!(work.inflight(), 0);
    }
}
