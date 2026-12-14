//! Regression tests for the S3 review (docs/123 §5.5a). Interleavings are forced
//! with the test-only hooks in `task_binding_publish.rs` (before the write
//! transaction, after commit, and while waiting for `publish_order`) instead of
//! sleeps, except where noted.
use super::publish::test_hooks::Hook;
use super::*;
use crate::repository::Database;
use serde_json::{json, Value};
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

type Log = Arc<parking_lot::Mutex<Vec<String>>>;

/// Bound for every cross-thread hand-off, so a broken interleaving fails instead
/// of hanging the test run.
const RECV_TIMEOUT: Duration = Duration::from_secs(5);

struct LogEmitter(Log);

impl EventEmitter for LogEmitter {
    fn emit(&self, _event: &str, payload: Value) -> anyhow::Result<()> {
        let binding = &payload["binding"];
        self.0.lock().push(format!(
            "{}:{}:{}:{}:{}",
            payload["op"].as_str().unwrap_or_default(),
            payload["id"].as_str().unwrap_or_default(),
            binding["status"].as_str().unwrap_or("-"),
            binding["reportRevision"].as_i64().unwrap_or(-1),
            binding["completionSummary"].as_str().unwrap_or("-"),
        ));
        Ok(())
    }
}

fn open(path: &Path) -> Arc<TaskBindingService> {
    let db = Arc::new(Database::new(path.to_path_buf()).unwrap());
    Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(db),
    )))
}

fn pair() -> (
    tempfile::TempDir,
    Arc<TaskBindingService>,
    Arc<TaskBindingService>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let (a, b) = (open(&path), open(&path));
    (dir, a, b)
}

/// 两个服务开在同一个库文件上的三种组合（docs/123 §8.4.6 / §8.4a）：两个桌面主库，
/// 主库 + daemon follower，follower + 主库。follower 用 daemon 窗口打开（S8b-R）。
fn pairs() -> Vec<(
    tempfile::TempDir,
    Arc<TaskBindingService>,
    Arc<TaskBindingService>,
)> {
    let (leaders, a, b) = pair();
    let mut out = vec![(leaders, a, b)];
    for follower_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let desktop = open(&path);
        let follower = open_follower(&path);
        out.push(if follower_first {
            (dir, follower, desktop)
        } else {
            (dir, desktop, follower)
        });
    }
    out
}

fn open_follower(path: &Path) -> Arc<TaskBindingService> {
    let opened =
        Database::open_follower(path, crate::repository::daemon_follower_window()).unwrap();
    assert_eq!(opened.access, crate::repository::FollowerAccess::ReadWrite);
    Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(Arc::new(opened.database)),
    )))
}

fn logged(service: &TaskBindingService) -> Log {
    let log: Log = Arc::default();
    service.set_emitter(Arc::new(LogEmitter(log.clone())));
    log
}

fn create(service: &TaskBindingService, value: Value) -> TaskBinding {
    let mut request = json!({ "title": "Task", "projectPath": "D:/repo" });
    request
        .as_object_mut()
        .unwrap()
        .extend(value.as_object().unwrap().clone());
    service
        .create(serde_json::from_value(request).unwrap())
        .unwrap()
}

fn leader(service: &TaskBindingService) -> TaskBinding {
    service
        .register_plan_leader(
            serde_json::from_value(json!({
                "planPath": "D:/repo/.claude/plans/plan.md",
                "projectPath": "D:/repo",
                "sessionId": "pty-leader"
            }))
            .unwrap(),
        )
        .unwrap()
}

fn worker(service: &TaskBindingService, leader_id: &str, value: Value) -> AppResult<TaskBinding> {
    let mut request = json!({ "leaderId": leader_id, "projectPath": "D:/repo" });
    request
        .as_object_mut()
        .unwrap()
        .extend(value.as_object().unwrap().clone());
    service.register_plan_worker(serde_json::from_value(request).unwrap())
}

fn all_rows(service: &TaskBindingService) -> Vec<TaskBinding> {
    service
        .query(TaskBindingQuery {
            limit: Some(200),
            ..Default::default()
        })
        .unwrap()
        .items
}

/// Review #1: the leader is resolved inside the write transaction.
#[test]
fn worker_registration_never_orphans_a_worker_under_a_concurrent_cascade_delete() {
    for (_dir, a, b) in pairs() {
        orphan_case(a, b);
    }
}

fn orphan_case(a: Arc<TaskBindingService>, b: Arc<TaskBindingService>) {
    let leader = leader(&a);
    let leader_id = leader.id.clone();
    // B commits the cascade delete after A was asked to register, before A's tx.
    a.test_hooks.set(Hook::BeforeTx, move || {
        assert!(b.delete_cascade(&leader_id).unwrap());
    });
    let error = worker(&a, &leader.id, json!({ "sessionId": "pty-worker" })).unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
    assert!(all_rows(&a).is_empty(), "orphan worker left behind");
}

/// Review #2: reconcile only writes the attempt it looked at (session + revision).
#[test]
fn reconcile_leaves_a_worker_that_was_re_registered_meanwhile() {
    let (_dir, a, b) = pair();
    let leader = leader(&a);
    let key = PlanCollaborationKey {
        leader_id: Some(leader.id.clone()),
        ..Default::default()
    };
    let registered = |session: &str, pane: &str| json!({ "sessionId": session, "resumeId": "resume-1", "paneId": pane });
    let first = worker(&a, &leader.id, registered("pty-s1", "pane-1")).unwrap();

    // S1 is dead: A plans running -> waiting, B re-registers on the resume id
    // with live session S2 (still running) before A writes.
    let (b2, leader_id) = (b.clone(), leader.id.clone());
    a.test_hooks.set(Hook::BeforeTx, move || {
        worker(&b2, &leader_id, registered("pty-s2", "pane-2")).unwrap();
    });
    let view = a
        .reconcile_plan_collaboration(key.clone(), vec![], false)
        .unwrap();
    let row = a.get(&first.id).unwrap().unwrap();
    assert_eq!(row.session_id.as_deref(), Some("pty-s2"));
    assert_eq!(row.status, TaskBindingStatus::Running);
    assert_eq!(view.workers[0].status, TaskBindingStatus::Running);

    // Same for the pane/tab write: A saw S2 live in pane-9, B moved to S3/pane-3.
    let (b3, leader_id) = (b.clone(), leader.id.clone());
    a.test_hooks.set(Hook::BeforeTx, move || {
        worker(&b3, &leader_id, registered("pty-s3", "pane-3")).unwrap();
    });
    let live = PlanLiveSession {
        session_id: "pty-s2".into(),
        pane_id: Some("pane-9".into()),
        tab_id: None,
    };
    a.reconcile_plan_collaboration(key, vec![live], false)
        .unwrap();
    let row = a.get(&first.id).unwrap().unwrap();
    assert_eq!(row.session_id.as_deref(), Some("pty-s3"));
    assert_eq!(row.pane_id.as_deref(), Some("pane-3"));
}

/// Review #3: an exit for a session without a binding takes no write lock.
#[test]
fn terminal_exit_without_a_binding_does_not_wait_for_the_write_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let db = Arc::new(Database::new(path.clone()).unwrap());
    db.connection()
        .unwrap()
        .busy_timeout(Duration::from_millis(20))
        .unwrap();
    let service = TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)));
    let blocker = rusqlite::Connection::open(&path).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(service
        .record_terminal_exit("pty-unknown", 0)
        .unwrap()
        .is_none());
    blocker.execute_batch("COMMIT").unwrap();
}

/// Review #4: a delete committed after an update is also published after it.
#[test]
fn a_stale_update_is_never_published_after_a_later_delete() {
    let service = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap())),
    )));
    let log = logged(&service);
    let binding = create(&service, json!({}));
    log.lock().clear();

    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (state_tx, state_rx) = mpsc::channel::<&str>();
    let blocked = state_tx.clone();
    service.test_hooks.set(Hook::OrderContended, move || {
        blocked.send("blocked").unwrap();
    });
    // A has committed its update; let B delete and wait until B either blocks on
    // publish_order or has finished (only possible without the ordering).
    service.test_hooks.set(Hook::AfterCommit, move || {
        go_tx.send(()).unwrap();
        state_rx.recv_timeout(RECV_TIMEOUT).unwrap();
    });
    std::thread::scope(|scope| {
        let (deleting, id) = (&service, &binding.id);
        let deleter = scope.spawn(move || {
            go_rx.recv_timeout(RECV_TIMEOUT).unwrap();
            assert!(deleting.delete(id).unwrap());
            let _ = state_tx.send("done");
        });
        service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    title: Some("stale".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        deleter.join().unwrap();
    });
    let id = &binding.id;
    assert_eq!(
        *log.lock(),
        vec![
            format!("update:{id}:pending:0:-"),
            format!("delete:{id}:-:-1:-")
        ]
    );
}

/// Review #5: callbacks run outside every service lock, in commit order.
#[test]
fn an_observer_can_write_back_into_the_service_without_deadlocking() {
    let service = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap())),
    )));
    let log = logged(&service);
    let parent = create(&service, json!({}));
    let child = create(&service, json!({ "parentId": parent.id }));
    let weak = Arc::downgrade(&service);
    let parent_id = parent.id.clone();
    service.set_terminal_observer(Arc::new(move |done: &TaskBinding| {
        let service = weak.upgrade().unwrap();
        service
            .update_patch(&parent_id, json!({ "metadata": { "lastChild": done.id } }))
            .unwrap();
    }));
    log.lock().clear();

    let (done_tx, done_rx) = mpsc::channel();
    let worker_service = service.clone();
    let child_id = child.id.clone();
    // Builder (not thread::spawn): a deadlock must fail the test, not hang it.
    std::thread::Builder::new()
        .spawn(move || {
            let result = worker_service.update_returning_previous_status(
                &child_id,
                UpdateTaskBindingRequest {
                    status: Some(TaskBindingStatus::Completed),
                    ..Default::default()
                },
            );
            let _ = done_tx.send(result.map(|_| ()));
        })
        .unwrap();
    done_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("observer write-back deadlocked")
        .unwrap();
    assert_eq!(
        *log.lock(),
        vec![
            format!("update:{}:completed:1:-", child.id),
            format!("update:{}:pending:0:-", parent.id),
        ]
    );
    let parent = service.get(&parent.id).unwrap().unwrap();
    assert_eq!(parent.metadata, Some(json!({ "lastChild": child.id })));
}

/// Review #8: delete_cascade lists and deletes descendants under one write lock,
/// so a child committed while it waited is deleted too. Uses a short hold: the
/// point is the window between a deferred read and its write.
#[test]
fn cascade_delete_includes_a_child_committed_while_it_waited() {
    let (dir, a, _b) = pair();
    let log = logged(&a);
    let root = create(&a, json!({}));
    let blocker = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    blocker
        .execute(
            "INSERT INTO task_bindings (id, title, role, parent_id, project_path, cli_tool, status,
                progress, sort_order, created_at, updated_at, report_revision)
             VALUES ('late-child', 'Late', 'task', ?1, 'D:/repo', 'codex', 'pending', 0, 0,
                't', 't', 0)",
            [&root.id],
        )
        .unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    a.test_hooks.set(Hook::BeforeTx, move || {
        started_tx.send(()).unwrap();
    });
    std::thread::scope(|scope| {
        let deleting = scope.spawn(|| a.delete_cascade(&root.id));
        started_rx.recv_timeout(RECV_TIMEOUT).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        blocker.execute_batch("COMMIT").unwrap();
        assert!(deleting.join().unwrap().unwrap());
    });
    assert!(all_rows(&a).is_empty());
    let mut ops = log.lock().clone();
    ops.retain(|entry| entry.starts_with("delete:"));
    assert_eq!(ops.len(), 2, "{ops:?}");
}

/// Review #9: worker registration normalizes the session id for lookup and storage.
#[test]
fn worker_registration_trims_the_session_before_lookup_and_persist() {
    let (_dir, a, _b) = pair();
    let leader = leader(&a);
    let first = worker(&a, &leader.id, json!({ "sessionId": "pty-2" })).unwrap();
    let again = worker(&a, &leader.id, json!({ "sessionId": " pty-2 " })).unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.session_id.as_deref(), Some("pty-2"));
    let padded = worker(
        &a,
        &leader.id,
        json!({ "sessionId": " pty-3 ", "resumeId": " r3 " }),
    )
    .unwrap();
    assert_eq!(padded.session_id.as_deref(), Some("pty-3"));
    let by_resume = worker(
        &a,
        &leader.id,
        json!({ "sessionId": "pty-4", "resumeId": "r3" }),
    )
    .unwrap();
    assert_eq!(by_resume.id, padded.id);
    assert_eq!(all_rows(&a).len(), 3);
}

/// Review #10 (M5): another process commits between this writer's commit and its
/// return; the returned row and the event still describe this writer's write.
#[test]
fn returned_row_and_event_are_this_writers_even_if_another_commits_right_after() {
    for (_dir, a, b) in pairs() {
        returned_row_case(a, b);
    }
}

fn returned_row_case(a: Arc<TaskBindingService>, b: Arc<TaskBindingService>) {
    let log = logged(&a);
    let binding = create(&a, json!({}));
    log.lock().clear();
    let report = |summary: &str| UpdateTaskBindingRequest {
        status: Some(TaskBindingStatus::Completed),
        completion_summary: Some(summary.into()),
        ..Default::default()
    };
    let id = binding.id.clone();
    a.test_hooks.set(Hook::AfterCommit, move || {
        let (old, updated) = b
            .update_returning_previous_report_revision(&id, report("b"))
            .unwrap();
        assert_eq!((old, updated.report_revision), (Some(1), 2));
    });
    let (old, updated) = a
        .update_returning_previous_report_revision(&binding.id, report("a"))
        .unwrap();
    assert_eq!((old, updated.report_revision), (Some(0), 1));
    assert_eq!(updated.completion_summary.as_deref(), Some("a"));
    assert_eq!(
        *log.lock(),
        vec![format!("update:{}:completed:1:a", binding.id)]
    );
    let row = a.get(&binding.id).unwrap().unwrap();
    assert_eq!(
        (row.report_revision, row.completion_summary.as_deref()),
        (2, Some("b"))
    );
}

/// Review round 2: a panicking callback neither strands another writer's queued
/// publications nor unwinds the writer that happens to be draining them.
#[test]
fn a_panicking_callback_does_not_strand_or_unwind_other_writers() {
    let service = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap())),
    )));
    let log = logged(&service);
    let parent = create(&service, json!({}));
    let a = create(&service, json!({ "parentId": parent.id }));
    let b = create(
        &service,
        json!({ "parentId": parent.id, "sessionId": "pty-b" }),
    );
    service
        .update(
            &b.id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Running),
                ..Default::default()
            },
        )
        .unwrap();

    let (in_callback_tx, in_callback_rx) = mpsc::channel::<()>();
    let (b_returned_tx, b_returned_rx) = mpsc::channel::<()>();
    let in_callback_tx = parking_lot::Mutex::new(Some(in_callback_tx));
    let b_returned_rx = parking_lot::Mutex::new(b_returned_rx);
    let a_id = a.id.clone();
    // A's terminal callback holds A's drain open until B has queued and returned,
    // then panics; B's own terminal callback (drained by A) panics too.
    service.set_terminal_observer(Arc::new(move |done: &TaskBinding| {
        if done.id == a_id {
            if let Some(tx) = in_callback_tx.lock().take() {
                tx.send(()).unwrap();
                b_returned_rx.lock().recv_timeout(RECV_TIMEOUT).unwrap();
            }
        }
        panic!("observer failure for {}", done.id);
    }));
    let unreported = log.clone();
    service.set_unreported_exit_observer(
        "test",
        Arc::new(move |binding: &TaskBinding| {
            unreported.lock().push(format!("unreported:{}", binding.id));
        }),
    );
    log.lock().clear();

    std::thread::scope(|scope| {
        let writer_a = scope.spawn(|| {
            service.update_returning_previous_status(
                &a.id,
                UpdateTaskBindingRequest {
                    status: Some(TaskBindingStatus::Completed),
                    ..Default::default()
                },
            )
        });
        in_callback_rx.recv_timeout(RECV_TIMEOUT).unwrap();
        // B commits while A is draining: B only queues and returns.
        let exited = service.record_terminal_exit("pty-b", 1).unwrap().unwrap();
        assert_eq!(exited.status, TaskBindingStatus::Failed);
        b_returned_tx.send(()).unwrap();
        let (old, updated) = writer_a
            .join()
            .expect("writer A must not unwind")
            .expect("writer A's commit succeeded");
        assert_eq!(old, Some(TaskBindingStatus::Pending));
        assert_eq!(updated.status, TaskBindingStatus::Completed);
    });
    // B's events arrived without any third write.
    assert_eq!(
        *log.lock(),
        vec![
            format!("update:{}:completed:1:-", a.id),
            format!("update:{}:failed:2:-", b.id),
            format!("unreported:{}", b.id),
        ]
    );
}

/// A panic payload whose destructor panics again.
struct PanickyDrop;

impl Drop for PanickyDrop {
    fn drop(&mut self) {
        panic!("panic payload destructor panicked");
    }
}

fn service_with_child(log_unreported: bool) -> (Arc<TaskBindingService>, Log, TaskBinding) {
    let service = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap())),
    )));
    let log = logged(&service);
    let parent = create(&service, json!({}));
    let child = create(&service, json!({ "parentId": parent.id }));
    if log_unreported {
        let unreported = log.clone();
        service.set_unreported_exit_observer(
            "test",
            Arc::new(move |binding: &TaskBinding| {
                unreported.lock().push(format!("unreported:{}", binding.id));
            }),
        );
    }
    (service, log, child)
}

/// Review round 3 (b): a payload whose Drop panics is contained too, so the
/// draining writer returns Ok and another writer's queued events still go out.
#[test]
fn a_panic_payload_whose_drop_panics_is_contained() {
    let (service, log, a) = service_with_child(true);
    let b = create(
        &service,
        json!({ "parentId": a.parent_id, "sessionId": "pty-b" }),
    );
    service
        .update(
            &b.id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Running),
                ..Default::default()
            },
        )
        .unwrap();

    let (in_callback_tx, in_callback_rx) = mpsc::channel::<()>();
    let (b_returned_tx, b_returned_rx) = mpsc::channel::<()>();
    let in_callback_tx = parking_lot::Mutex::new(Some(in_callback_tx));
    let b_returned_rx = parking_lot::Mutex::new(b_returned_rx);
    let a_id = a.id.clone();
    service.set_terminal_observer(Arc::new(move |done: &TaskBinding| {
        if done.id == a_id {
            if let Some(tx) = in_callback_tx.lock().take() {
                tx.send(()).unwrap();
                b_returned_rx.lock().recv_timeout(RECV_TIMEOUT).unwrap();
                std::panic::panic_any(PanickyDrop);
            }
        }
    }));
    log.lock().clear();

    std::thread::scope(|scope| {
        let writer_a = scope.spawn(|| {
            service.update(
                &a.id,
                UpdateTaskBindingRequest {
                    status: Some(TaskBindingStatus::Completed),
                    ..Default::default()
                },
            )
        });
        in_callback_rx.recv_timeout(RECV_TIMEOUT).unwrap();
        service.record_terminal_exit("pty-b", 1).unwrap().unwrap();
        b_returned_tx.send(()).unwrap();
        let updated = writer_a
            .join()
            .expect("writer A must not unwind")
            .expect("writer A's commit succeeded");
        assert_eq!(updated.status, TaskBindingStatus::Completed);
    });
    assert_eq!(
        *log.lock(),
        vec![
            format!("update:{}:completed:1:-", a.id),
            format!("update:{}:failed:2:-", b.id),
            format!("unreported:{}", b.id),
        ]
    );
}

/// Review round 3 (a): if the drain unwinds anyway (forced here by a test hook
/// outside the contained callbacks), the guard clears `draining`, and the next
/// writer drains the backlog left behind, in order, before its own events.
#[test]
fn after_a_drain_unwinds_the_next_writer_drains_the_backlog() {
    let (service, log, child) = service_with_child(false);
    let other = create(&service, json!({}));
    let terminal = log.clone();
    service.set_terminal_observer(Arc::new(move |done: &TaskBinding| {
        terminal.lock().push(format!("terminal:{}", done.id));
    }));
    log.lock().clear();

    // Unwind right after A's update event, leaving A's terminal callback queued.
    service
        .test_hooks
        .set(Hook::AfterDeliver, || panic!("drain unwound"));
    let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
        service.update(
            &child.id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Completed),
                ..Default::default()
            },
        )
    }));
    assert!(unwound.is_err());
    assert_eq!(
        *log.lock(),
        vec![format!("update:{}:completed:1:-", child.id)]
    );

    service
        .update(
            &other.id,
            UpdateTaskBindingRequest {
                title: Some("next".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        *log.lock(),
        vec![
            format!("update:{}:completed:1:-", child.id),
            format!("terminal:{}", child.id),
            format!("update:{}:pending:0:-", other.id),
        ]
    );
}

/// Codex S8b-R 第一轮第 4 条：follower 的写入已提交、但恢复 `query_only` 失败
/// （`CommittedButCleanupFailed`）时，调用方照样拿到结果、提交后的通知照样发且只发一次；
/// 失败信号留在 follower 状态里（不可写，要 refresh），refresh 之后能再写。
#[test]
fn a_follower_write_committed_with_a_cleanup_failure_still_publishes_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let desktop = open(&path);
    let follower_db = Arc::new(
        Database::open_follower(&path, crate::repository::daemon_follower_window())
            .unwrap()
            .database,
    );
    let service = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::new(follower_db.clone()),
    )));
    let log = logged(&service);
    let binding = create(&service, json!({}));
    log.lock().clear();

    let updated = crate::repository::fail_restore_once(|| {
        service.update(
            &binding.id,
            UpdateTaskBindingRequest {
                title: Some("committed".into()),
                ..Default::default()
            },
        )
    })
    .expect("the write committed; the caller gets the row");
    assert_eq!(updated.title, "committed");
    let id = &binding.id;
    assert_eq!(*log.lock(), vec![format!("update:{id}:pending:0:-")]);
    assert_eq!(desktop.get(id).unwrap().unwrap().title, "committed");

    let status = follower_db.follower_status().unwrap();
    assert_eq!(
        status.access,
        crate::repository::FollowerAccess::ReadOnly(
            crate::repository::ReadOnlyReason::VerificationFailed
        )
    );
    let refused = service
        .update(
            id,
            UpdateTaskBindingRequest {
                title: Some("refused".into()),
                ..Default::default()
            },
        )
        .unwrap_err();
    assert_eq!(refused.code(), Some("DB_FOLLOWER_READ_ONLY"), "{refused}");
    assert_eq!(
        log.lock().len(),
        1,
        "nothing published for the refused write"
    );

    follower_db.refresh_follower().unwrap();
    service
        .update(
            id,
            UpdateTaskBindingRequest {
                title: Some("after refresh".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(desktop.get(id).unwrap().unwrap().title, "after refresh");
    assert_eq!(log.lock().len(), 2);
}
