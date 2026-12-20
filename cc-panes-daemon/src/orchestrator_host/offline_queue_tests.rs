//! Real supervisor, SQLite follower, queue consumer, HTTP hooks and handover.
//! Only the terminal backend is a recorder. This verifies the submit boundary,
//! not ConPTY, a real CLI, login, cross-device pairing or model acceptance.

use std::sync::Arc;
use std::time::Duration;

use cc_panes_core::models::{
    orchestrator_settings::OrchestratorHostMode,
    task_queue::{QueueItemState, TaskQueueItemDraft, TaskQueueReason},
    CreateSessionRequest, TerminalReplaySnapshot,
};
use cc_panes_core::repository::TaskQueueRepository;
use cc_panes_core::services::{
    terminal_service::{SessionOutput, SessionStatus},
    AutomaticWriteAuthority, SessionStatusInfo, TerminalBackend,
};
use cc_panes_core::utils::{orchestrator_manifest, AppError, AppResult};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use crate::orchestrator_host::{
    supervisor_tests::{spawn_with_seed, stop, test_timings, until, wait_hosting, Env},
    surface_tests::test_seed,
    TermHooks,
};

const SESSION: &str = "offline-queue-pty";
const PROMPT: &str = "offline queue acceptance fixture";
const WAIT: Duration = Duration::from_secs(12);

/// Deliberately report idle even when the hook says WaitingInput. A queue
/// consumer relying only on terminal output would write into the approval prompt.
#[derive(Default)]
struct RecordingPty(Mutex<Vec<(String, String)>>);

impl TerminalBackend for RecordingPty {
    fn create_session(&self, _: CreateSessionRequest) -> AppResult<String> {
        Err(AppError::from("the queue must use the existing session"))
    }

    fn write(&self, _: &str, _: &str) -> AppResult<()> {
        panic!("automatic delivery must go through submit_text_to_session")
    }

    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.0.lock().push((session_id.to_owned(), text.to_owned()));
        Ok(())
    }

    fn resize(&self, _: &str, _: u16, _: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, _: &str) -> AppResult<()> {
        panic!("queue ownership changes must not kill existing terminals")
    }

    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        Ok(self.get_session_status(SESSION)?.into_iter().collect())
    }

    fn get_session_status(&self, id: &str) -> AppResult<Option<SessionStatusInfo>> {
        Ok((id == SESSION).then(|| SessionStatusInfo {
            session_id: id.to_owned(),
            status: SessionStatus::Idle,
            status_source: None,
            last_output_at: 0,
            pid: None,
            exit_code: None,
            current_tool_name: None,
            current_tool_use_id: None,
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

    fn get_session_output(&self, id: &str, _: usize) -> AppResult<SessionOutput> {
        Ok(SessionOutput {
            exited: None,
            retained: None,
            session_id: id.to_owned(),
            lines: vec![],
        })
    }

    fn get_session_replay_snapshot(&self, _: &str) -> AppResult<Option<TerminalReplaySnapshot>> {
        Ok(None)
    }

    fn automatic_write_authority(&self, _: &str) -> AppResult<AutomaticWriteAuthority> {
        Ok(AutomaticWriteAuthority::ExclusiveInProcess)
    }
}

async fn hook(env: &Env, port: u16, event: &str, expected: &str) {
    let (published, token) =
        orchestrator_manifest::read_active_endpoint(env.data_dir()).expect("test manifest");
    assert_eq!(published, port);
    let payload = json!({"ptySessionId": SESSION, "ccPaneEvent": event, "payload": {}}).to_string();
    let wire = format!(
        "POST /api/hook-event HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len()
    );
    let response = timeout(WAIT, async {
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        socket.write_all(wire.as_bytes()).await.unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        response
    })
    .await
    .expect("local test hook response");
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert_eq!(headers.split_whitespace().nth(1), Some("200"), "{response}");
    assert_eq!(serde_json::from_str::<Value>(body).unwrap()["to"], expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offline_queue_holds_for_input_then_submits_once_across_host_terms() {
    let env = Env::new();
    let queue = TaskQueueRepository::new(env.desktop_db.clone());
    queue.set_global_enabled(true, 1).unwrap();
    let (mut seed, _) = test_seed(env.data_dir());
    let pty = Arc::new(RecordingPty::default());
    Arc::get_mut(&mut seed).unwrap().terminal_backend = pty.clone();
    let control = seed.control.clone();
    let mut running = spawn_with_seed(
        &env,
        OrchestratorHostMode::Auto,
        test_timings(),
        control,
        TermHooks::default(),
        seed,
    );
    let (epoch, port) = wait_hosting(&mut running.status).await;
    assert_eq!(env.lease_row().epoch, epoch);
    assert!(running.control.host_link().desktop_absent());
    assert!(running.control.providers().primary_instance().is_none());

    // Add only after the waiting hook. No Desktop worker or manual schedule
    // call: the daemon must find the persisted row using its own level scan.
    hook(&env, port, "waiting-input", "waitingInput").await;
    let draft = TaskQueueItemDraft::new(PROMPT, vec![]).unwrap();
    let snapshot = queue.add_item(SESSION, &draft, 2).unwrap();
    let item_id = snapshot.items[0].id.clone();
    timeout(WAIT, async {
        loop {
            if let Ok(snapshot) = queue.snapshot(SESSION) {
                if snapshot.reason == Some(TaskQueueReason::WaitingInput) {
                    assert_eq!(snapshot.items.len(), 1);
                    assert_eq!(snapshot.items[0].id, item_id);
                    assert_eq!(snapshot.items[0].state, QueueItemState::Queued);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("the consumer must observe WaitingInput before the test continues");
    assert!(pty.0.lock().is_empty());

    hook(&env, port, "turn-end", "idle").await;
    timeout(WAIT, async {
        while !queue.snapshot(SESSION).is_ok_and(|s| s.items.is_empty()) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("the daemon must acknowledge and remove the head");
    let expected = vec![(SESSION.to_owned(), PROMPT.to_owned())];
    assert_eq!(*pty.0.lock(), expected);

    running.control.host_link().request_handover();
    until(&mut running.status, "first queue term closed", |s| {
        !s.terms.is_empty()
    })
    .await;
    let (next_epoch, next_port) = wait_hosting(&mut running.status).await;
    assert!(next_epoch > epoch);
    assert!(running.control.host_link().desktop_absent());
    hook(&env, next_port, "prompt-before", "thinking").await;
    hook(&env, next_port, "turn-end", "idle").await;
    stop(running).await;
    assert!(queue.snapshot(SESSION).unwrap().items.is_empty());
    assert_eq!(
        *pty.0.lock(),
        expected,
        "an acknowledged head must not be replayed"
    );
}
