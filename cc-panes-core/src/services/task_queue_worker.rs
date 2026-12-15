//! Single task-queue consumer shared by the desktop and the local daemon.
//! The advisory lock spans recovery, claim, terminal I/O and acknowledgement.
//! It is independent of the lease: a late blocking submission must finish before
//! another host can classify its delivery or claim the next item.
use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use crate::models::task_queue::{QueueItemState, TaskQueueClaim};
use crate::services::{
    terminal_service::SessionStatus, BackendTaskQueueDispatchGateway, SessionStateMachine,
    TaskQueueDispatchGateway, TaskQueueDispatchOutcome, TaskQueueDispatcher, TaskQueueReadiness,
    TaskQueueService, TaskQueueSubmitFailure, TerminalBackend,
};
use crate::utils::{AppError, AppResult};
use tokio::sync::{mpsc, watch};
use tracing::{debug, warn};

const LEVEL_SCAN_INTERVAL: Duration = Duration::from_secs(3);
const LEVEL_SCAN_BATCH_SIZE: usize = 64;
const IMAGE_CLEANUP_INTERVAL: Duration = Duration::from_secs(60);
pub const UPDATED: &str = "task-queue-updated";

pub type Permit = Box<dyn Send>;
pub type Enter = Arc<dyn Fn() -> Option<Permit> + Send + Sync>;
pub type Epoch = Arc<dyn Fn() -> Option<i64> + Send + Sync>;
pub type MayWrite = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct QueueHost {
    pub service: Arc<TaskQueueService>,
    pub machine: Arc<SessionStateMachine>,
    pub backend: Arc<dyn Fn() -> Arc<dyn TerminalBackend> + Send + Sync>,
    pub publish: Arc<dyn Fn(&str) + Send + Sync>,
    pub data_dir: PathBuf,
    pub epoch: Epoch,
    pub may_write: MayWrite,
    pub enter: Enter,
}

/// Expired heartbeats are never sufficient to start or continue a dispatch.
pub fn active_lease(
    repo: &crate::repository::LeaseRepository,
) -> Option<crate::models::orchestration_lease::LeaseRow> {
    use crate::models::orchestration_lease::{
        lease_vacancy, LeaseVacancy, ORCHESTRATION_LEASE_NAME,
    };
    let row = repo.read(ORCHESTRATION_LEASE_NAME).ok()??;
    (lease_vacancy(&row, chrono::Utc::now()) == LeaseVacancy::Live).then_some(row)
}

struct Exclusive(File);
impl Drop for Exclusive {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl QueueHost {
    fn exclusive(&self) -> AppResult<Option<Exclusive>> {
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(self.data_dir.join("task-queue-consumer.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Exclusive(file))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(AppError::from(error)),
        }
    }
}

enum Work {
    Session(String),
    Scan,
    Prune,
    Exited(String),
}

struct Term {
    host: Arc<QueueHost>,
    epoch: i64,
    stopped: Arc<AtomicBool>,
}

impl Term {
    fn current(&self) -> bool {
        !self.stopped.load(Ordering::Acquire) && (self.host.epoch)() == Some(self.epoch)
    }

    fn ready_on(
        &self,
        backend: Arc<dyn TerminalBackend>,
        id: &str,
    ) -> AppResult<TaskQueueReadiness> {
        if !self.current() || !(self.host.may_write)(id) {
            return Ok(TaskQueueReadiness::AutomaticWriteUnavailable);
        }
        BackendTaskQueueDispatchGateway::new(backend, self.host.machine.clone()).readiness(id)
    }
}

impl TaskQueueDispatchGateway for Term {
    fn readiness(&self, id: &str) -> AppResult<TaskQueueReadiness> {
        self.ready_on((self.host.backend)(), id)
    }
    fn submit_text(&self, _id: &str, _prompt: &str) -> Result<(), TaskQueueSubmitFailure> {
        Err(TaskQueueSubmitFailure::NotReady(
            TaskQueueReadiness::AutomaticWriteUnavailable,
        ))
    }
    fn submit_claim(
        &self,
        claim: &TaskQueueClaim,
        prompt: &str,
    ) -> Result<(), TaskQueueSubmitFailure> {
        let id = &claim.item.session_id;
        let backend = (self.host.backend)();
        let readiness = self
            .ready_on(backend.clone(), id)
            .map_err(TaskQueueSubmitFailure::Definite)?;
        if readiness != TaskQueueReadiness::Ready {
            return Err(TaskQueueSubmitFailure::NotReady(readiness));
        }
        // A remote readiness check can take long enough for a pause or global
        // settings change. Recheck the head and the dispatch generation.
        let service = &self.host.service;
        let snapshot = service
            .snapshot(id)
            .map_err(TaskQueueSubmitFailure::Definite)?;
        let runtime = service
            .repository()
            .runtime()
            .map_err(TaskQueueSubmitFailure::Definite)?;
        if !runtime.enabled {
            return Err(TaskQueueSubmitFailure::NotReady(
                TaskQueueReadiness::GlobalDisabled,
            ));
        }
        if snapshot.paused
            || runtime.dispatch_generation != claim.dispatch_generation
            || !snapshot.items.first().is_some_and(|item| {
                item.id == claim.item.id && item.state == QueueItemState::Dispatching
            })
        {
            return Err(TaskQueueSubmitFailure::NotReady(
                TaskQueueReadiness::ConfirmingIdle,
            ));
        }
        if !self.current() || !(self.host.may_write)(id) {
            return Err(TaskQueueSubmitFailure::NotReady(
                TaskQueueReadiness::AutomaticWriteUnavailable,
            ));
        }
        backend
            .submit_text_to_session(id, prompt)
            .map_err(TaskQueueSubmitFailure::DeliveryUnknown)
    }
    fn mark_submit_started(&self, id: &str) {
        self.host.machine.mark_automatic_submit_started(id);
    }
}

pub struct Consumer {
    tx: mpsc::Sender<Work>,
    cancel: watch::Sender<bool>,
    stopped: Arc<AtomicBool>,
}

impl Consumer {
    pub fn start(runtime: &tokio::runtime::Handle, host: QueueHost) -> Self {
        let (tx, mut commands) = mpsc::channel(256);
        let (cancel, mut shutdown) = watch::channel(false);
        let stopped = Arc::new(AtomicBool::new(false));
        let mut transitions = host.machine.subscribe_transitions();
        let mut state = WorkerState::new(host, stopped.clone());
        runtime.spawn(async move {
            let mut ticker = tokio::time::interval(LEVEL_SCAN_INTERVAL);
            let mut cleanup = tokio::time::interval(IMAGE_CLEANUP_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            cleanup.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                if *shutdown.borrow() {
                    break;
                }
                let work = tokio::select! {
                    _ = shutdown.changed()=>break,
                    cmd=commands.recv()=>match cmd { Some(c)=>c, None=>break },
                    transition=transitions.recv()=>match transition {
                        Ok(t) if t.to==SessionStatus::Exited=>Work::Exited(t.pty_session_id),
                        Ok(t)=>Work::Session(t.pty_session_id),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_))=>Work::Scan,
                        Err(tokio::sync::broadcast::error::RecvError::Closed)=>break,
                    },
                    _=ticker.tick()=>Work::Scan,
                    _=cleanup.tick()=>Work::Prune,
                };
                // One serialized batch. Hold the permit inside the blocking
                // closure even if the runtime cancels this outer async task.
                let result = tokio::task::spawn_blocking(move || {
                    if let Err(error) = state.consume(work) {
                        warn!(%error,"task queue check deferred");
                    }
                    state
                })
                .await;
                match result {
                    Ok(next) => state = next,
                    Err(error) => {
                        warn!(%error,"task queue consumer stopped");
                        break;
                    }
                }
            }
        });
        Self {
            tx,
            cancel,
            stopped,
        }
    }

    pub fn schedule(&self, id: impl Into<String>) {
        let _ = self.tx.try_send(Work::Session(id.into()));
    }
    pub fn schedule_all(&self) {
        let _ = self.tx.try_send(Work::Scan);
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.cancel.send_replace(true);
    }
}

impl Drop for Consumer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct WorkerState {
    host: Arc<QueueHost>,
    stopped: Arc<AtomicBool>,
    active: Option<(Arc<Term>, TaskQueueDispatcher)>,
    cursor: usize,
}

impl WorkerState {
    fn new(host: QueueHost, stopped: Arc<AtomicBool>) -> Self {
        Self {
            host: Arc::new(host),
            stopped,
            active: None,
            cursor: 0,
        }
    }

    fn consume(&mut self, work: Work) -> AppResult<()> {
        let host = &self.host;
        if self.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        let Some(_permit) = (host.enter)() else {
            return Ok(());
        };
        let Some(epoch) = (host.epoch)() else {
            return Ok(());
        };
        let Some(_exclusive) = host.exclusive()? else {
            return Ok(());
        };
        if self
            .active
            .as_ref()
            .is_none_or(|(term, _)| term.epoch != epoch)
        {
            let term = Arc::new(Term {
                host: host.clone(),
                epoch,
                stopped: self.stopped.clone(),
            });
            if !term.current() {
                return Ok(());
            }
            let recovered = host.service.repository().recover_inflight(now_millis())?;
            if recovered > 0 {
                warn!(
                    recovered,
                    "task queue recovered interrupted dispatches as unknown"
                );
            }
            for id in host.service.repository().active_session_ids()? {
                host.machine.register_for_automatic_submit(&id);
                if recovered > 0 {
                    (host.publish)(&id);
                }
            }
            self.active = Some((
                term.clone(),
                TaskQueueDispatcher::new(host.service.clone(), term),
            ));
        }
        let Some((term, dispatcher)) = &self.active else {
            return Ok(());
        };
        if !term.current() {
            return Ok(());
        }
        let ids = match work {
            Work::Session(id) => vec![id],
            Work::Exited(id) => {
                if let Err(error) = host.service.release_session_images(&id) {
                    warn!(%error,"task queue image cleanup failed");
                }
                vec![id]
            }
            Work::Prune => {
                host.service.prune_unreferenced_images()?;
                return Ok(());
            }
            Work::Scan => next_scan_batch(
                &host.service.repository().active_session_ids()?,
                &mut self.cursor,
                LEVEL_SCAN_BATCH_SIZE,
            ),
        };
        for id in ids {
            if !term.current() {
                break;
            }
            host.machine.register_for_automatic_submit(&id);
            match dispatcher.check_session(&id, now_millis()) {
                Ok(TaskQueueDispatchOutcome::Noop) => {}
                Ok(_) if term.current() => (host.publish)(&id),
                Ok(_) => break,
                Err(error) => debug!(%error,session_id=%id,"task queue dispatch check failed"),
            }
        }
        Ok(())
    }
}

fn next_scan_batch(sessions: &[String], cursor: &mut usize, limit: usize) -> Vec<String> {
    if sessions.is_empty() || limit == 0 {
        *cursor = 0;
        return Vec::new();
    }
    *cursor %= sessions.len();
    let count = sessions.len().min(limit);
    let batch = (0..count)
        .map(|offset| sessions[(*cursor + offset) % sessions.len()].clone())
        .collect();
    *cursor = (*cursor + count) % sessions.len();
    batch
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::next_scan_batch;

    #[test]
    fn bounded_scan_rotates_without_starving_tail_sessions() {
        let sessions = (0..5)
            .map(|index| format!("pty-{index}"))
            .collect::<Vec<_>>();
        let mut cursor = 0;

        assert_eq!(
            next_scan_batch(&sessions, &mut cursor, 2),
            vec!["pty-0", "pty-1"]
        );
        assert_eq!(
            next_scan_batch(&sessions, &mut cursor, 2),
            vec!["pty-2", "pty-3"]
        );
        assert_eq!(
            next_scan_batch(&sessions, &mut cursor, 2),
            vec!["pty-4", "pty-0"]
        );
    }
}

#[cfg(test)]
#[path = "task_queue_worker_tests.rs"]
mod consumer_tests;
