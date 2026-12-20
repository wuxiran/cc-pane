use super::*;
use crate::models::{
    task_queue::{TaskQueueControlPatch, TaskQueueItemDraft, TaskQueueReason},
    CreateSessionRequest, TerminalReplaySnapshot,
};
use crate::repository::{Database, TaskQueueRepository};
use crate::services::{
    terminal_service::SessionOutput, AutomaticWriteAuthority, SessionStatusInfo,
};
use cc_cli_adapters::CcPaneEvent;
use std::sync::{
    atomic::{AtomicI64, AtomicUsize},
    Mutex,
};

const SID: &str = "pty-1";

struct FakeBackend {
    status: Mutex<SessionStatus>,
    submit_calls: AtomicUsize,
    checks: AtomicUsize,
    unknown: AtomicBool,
    last_check: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl TerminalBackend for FakeBackend {
    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
        Err(AppError::from("no real PTYs"))
    }

    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
        self.submit_calls.fetch_add(1, Ordering::SeqCst);
        if self.unknown.load(Ordering::SeqCst) {
            return Err(AppError::from("lost ack"));
        }
        Ok(())
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, _session_id: &str) -> AppResult<()> {
        Ok(())
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(self.get_session_status("pty-1")?.into_iter().collect())
    }

    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        if session_id != "pty-1" {
            return Ok(None);
        }
        Ok(Some(SessionStatusInfo {
            session_id: session_id.to_string(),
            status: *self.status.lock().unwrap(),
            status_source: None,
            last_output_at: 0,
            pid: Some(42),
            exit_code: None,
            current_tool_name: Some("Bash".to_string()),
            current_tool_use_id: Some("tool-1".to_string()),
            current_tool_summary: None,
            updated_at: 0,
            osc_progress: None,
            resource_policy: None,
            job_memory_warning: None,
            runtime_kind: None,
            wsl_distro: None,
            heavy_queue: None,
        }))
    }

    fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: session_id.to_string(),
            lines: Vec::new(),
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        Ok(None)
    }

    fn automatic_write_authority(&self, _session_id: &str) -> AppResult<AutomaticWriteAuthority> {
        if self.checks.fetch_add(1, Ordering::SeqCst) == 2 {
            if let Some(hook) = self.last_check.lock().unwrap().take() {
                hook();
            }
        }
        Ok(AutomaticWriteAuthority::ExclusiveInProcess)
    }
}

struct Fixture {
    directory: tempfile::TempDir,
    queue: Arc<TaskQueueService>,
    machine: Arc<SessionStateMachine>,
    epoch: Arc<AtomicI64>,
    backend: Arc<FakeBackend>,
    may_write: Arc<AtomicBool>,
    published: Arc<AtomicUsize>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::new(directory.path().join("data.db")).unwrap());
        let queue = Arc::new(TaskQueueService::new(
            Arc::new(TaskQueueRepository::new(db)),
            directory.path().join("images"),
            directory.path().join("source"),
        ));
        queue.set_global_enabled(true, 1).unwrap();
        queue
            .add_item(SID, &TaskQueueItemDraft::new("test", vec![]).unwrap(), 2)
            .unwrap();
        let machine = Arc::new(SessionStateMachine::new());
        machine.on_event(
            SID,
            &CcPaneEvent::PromptBefore,
            None,
            &serde_json::json!({}),
        );
        machine.on_event(SID, &CcPaneEvent::TurnEnd, None, &serde_json::json!({}));
        Self {
            directory,
            queue,
            machine,
            epoch: Arc::new(AtomicI64::new(1)),
            backend: Arc::new(FakeBackend {
                status: Mutex::new(SessionStatus::Idle),
                submit_calls: AtomicUsize::new(0),
                checks: AtomicUsize::new(0),
                unknown: AtomicBool::new(false),
                last_check: Default::default(),
            }),
            may_write: Arc::new(AtomicBool::new(true)),
            published: Arc::new(AtomicUsize::new(0)),
        }
    }
    fn host(&self) -> QueueHost {
        let (backend, epoch, writable, published) = (
            self.backend.clone(),
            self.epoch.clone(),
            self.may_write.clone(),
            self.published.clone(),
        );
        QueueHost {
            backend: Arc::new(move || backend.clone()),
            epoch: Arc::new(move || {
                let value = epoch.load(Ordering::SeqCst);
                (value > 0).then_some(value)
            }),
            may_write: Arc::new(move |_| writable.load(Ordering::SeqCst)),
            publish: Arc::new(move |_| {
                published.fetch_add(1, Ordering::SeqCst);
            }),
            service: self.queue.clone(),
            machine: self.machine.clone(),
            data_dir: self.directory.path().to_owned(),
            enter: Arc::new(|| Some(Box::new(()))),
        }
    }
    fn worker(&self) -> WorkerState {
        WorkerState::new(self.host(), Arc::new(AtomicBool::new(false)))
    }
    fn sends(&self) -> usize {
        self.backend.submit_calls.load(Ordering::SeqCst)
    }
}

#[test]
fn no_recovery_behind_a_live_writer_or_without_a_term() {
    let fixture = Fixture::new();
    let repo = fixture.queue.repository();
    repo.claim_next(SID, repo.runtime().unwrap().dispatch_generation, 3)
        .unwrap()
        .unwrap();
    let mut worker = fixture.worker();
    let lock = fixture.host().exclusive().unwrap().unwrap();
    worker.consume(Work::Scan).unwrap();
    assert_eq!(
        fixture.queue.snapshot(SID).unwrap().items[0].state,
        QueueItemState::Dispatching
    );
    drop(lock);
    fixture.epoch.store(0, Ordering::SeqCst);
    worker.consume(Work::Scan).unwrap();
    assert_eq!(
        fixture.queue.snapshot(SID).unwrap().items[0].state,
        QueueItemState::Dispatching
    );
    fixture.epoch.store(2, Ordering::SeqCst);
    worker.consume(Work::Scan).unwrap();
    assert_eq!(
        fixture.queue.snapshot(SID).unwrap().items[0].state,
        QueueItemState::DeliveryUnknown
    );
    assert_eq!(fixture.sends(), 0);
}

#[test]
fn epoch_loss_or_pause_at_final_readiness_never_writes() {
    for action in ["lease", "pause", "claim", "disabled", "stop"] {
        let f = Fixture::new();
        let mut w = f.worker();
        let (epoch, queue, authority, stopped) = (
            f.epoch.clone(),
            f.queue.clone(),
            f.may_write.clone(),
            w.stopped.clone(),
        );
        *f.backend.last_check.lock().unwrap() = Some(Box::new(move || match action {
            "lease" => epoch.store(2, Ordering::SeqCst),
            "pause" => {
                queue
                    .update_control(
                        SID,
                        &TaskQueueControlPatch {
                            paused: Some(true),
                            ..Default::default()
                        },
                        5,
                    )
                    .unwrap();
            }
            "claim" => authority.store(false, Ordering::SeqCst),
            "disabled" => queue.set_global_enabled(false, 6).unwrap(),
            _ => stopped.store(true, Ordering::SeqCst),
        }));
        w.consume(Work::Scan).unwrap();
        assert_eq!(f.backend.checks.load(Ordering::SeqCst), 3, "{action}");
        assert_eq!(f.sends(), 0, "{action}");
        assert_eq!(
            f.queue.snapshot(SID).unwrap().items[0].state,
            QueueItemState::Queued,
            "{action}"
        );
    }
}

#[test]
fn unknown_delivery_is_never_replayed_by_a_new_term() {
    let f = Fixture::new();
    f.backend.unknown.store(true, Ordering::SeqCst);
    f.worker().consume(Work::Scan).unwrap();
    assert_eq!(
        f.queue.snapshot(SID).unwrap().items[0].state,
        QueueItemState::DeliveryUnknown
    );
    f.epoch.store(2, Ordering::SeqCst);
    f.worker().consume(Work::Scan).unwrap();
    assert_eq!(f.sends(), 1);
}

#[test]
fn live_approval_beats_stale_idle_and_next_turn_submits_once() {
    let f = Fixture::new();
    *f.backend.status.lock().unwrap() = SessionStatus::WaitingInput;
    let mut worker = f.worker();
    worker.consume(Work::Scan).unwrap();
    assert_eq!(f.sends(), 0);
    assert_eq!(
        f.queue.snapshot(SID).unwrap().reason,
        Some(TaskQueueReason::WaitingInput)
    );
    *f.backend.status.lock().unwrap() = SessionStatus::Idle;
    worker.consume(Work::Scan).unwrap();
    assert_eq!(f.sends(), 1);
    assert!(f.queue.snapshot(SID).unwrap().items.is_empty());
    assert!(f.published.load(Ordering::SeqCst) >= 2);
    worker.consume(Work::Scan).unwrap();
    assert_eq!(f.sends(), 1);
}
