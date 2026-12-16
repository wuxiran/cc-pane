use super::*;
use crate::repository::Database;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn repo_with_worker() -> TaskBindingRepository {
    let repo = TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap()));
    let binding: TaskBinding = serde_json::from_value(serde_json::json!({
        "id": "worker", "title": "Worker", "role": "worker", "projectPath": "D:/repo",
        "cliTool": "codex", "status": "running", "progress": 0, "sortOrder": 0,
        "sessionId": "s1", "reportRevision": 3, "createdAt": "t", "updatedAt": "t"
    }))
    .unwrap();
    repo.insert(&binding).unwrap();
    repo
}

#[test]
fn update_if_unchanged_requires_the_same_session_revision_and_status() {
    let repo = repo_with_worker();
    let waiting = UpdateTaskBindingRequest {
        status: Some(TaskBindingStatus::Waiting),
        ..Default::default()
    };
    let running = TaskBindingStatus::Running;
    let completed = TaskBindingStatus::Completed;
    let expect = |session_id, report_revision, status| RowExpectation {
        session_id,
        report_revision,
        status,
    };
    // Each predicate on its own must reject a row that moved on.
    for stale in [
        expect(Some("s2"), 3, Some(&running)),
        expect(None, 3, Some(&running)),
        expect(Some("s1"), 2, Some(&running)),
        expect(Some("s1"), 3, Some(&completed)),
    ] {
        assert!(!repo
            .write_tx(|tx| tx.update_if_unchanged("worker", &stale, &waiting))
            .unwrap());
    }
    let row = repo.get("worker").unwrap().unwrap();
    assert_eq!(row.status, TaskBindingStatus::Running);
    assert_eq!(row.updated_at, "t");
    assert!(repo
        .write_tx(|tx| tx.update_if_unchanged("worker", &expect(Some("s1"), 3, None), &waiting))
        .unwrap());
    assert_eq!(
        repo.get("worker").unwrap().unwrap().status,
        TaskBindingStatus::Waiting
    );
}

#[test]
fn busy_begin_waits_one_busy_timeout_without_retries_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let db = Database::new(path.clone()).unwrap();
    let timeout = Duration::from_millis(300);
    db.connection().unwrap().busy_timeout(timeout).unwrap();
    let db = Arc::new(db);
    let repo = TaskBindingRepository::new(db.clone());
    let blocker = rusqlite::Connection::open(&path).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut ran = false;
    let started = Instant::now();
    let error = repo
        .write_tx(|_| {
            ran = true;
            Ok(())
        })
        .unwrap_err();
    // A loaded runner can deschedule us for longer than the busy timeout.
    // Verify that SQLite waited, then count attempts directly below.
    assert!(started.elapsed() >= timeout, "lock wait returned early");
    assert!(!ran);
    assert!(error.to_string().contains("locked"), "{error}");
    // SQLite restarts the callback count at zero for each new BEGIN.
    // Permit one internal retry, then refuse. Any repository-level retry
    // would add another [0, 1] pair. The connection is synchronous.
    thread_local! {
        static BUSY_CALLS: std::cell::RefCell<Vec<i32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    db.connection()
        .unwrap()
        .busy_handler(Some(|count| {
            BUSY_CALLS.with(|calls| calls.borrow_mut().push(count));
            count == 0
        }))
        .unwrap();
    let error = repo
        .write_tx::<()>(|_| panic!("busy transaction ran"))
        .unwrap_err();
    assert!(error.to_string().contains("locked"), "{error}");
    BUSY_CALLS.with(|calls| assert_eq!(calls.take(), [0, 1]));
    blocker.execute_batch("COMMIT").unwrap();
    repo.write_tx(|_| Ok(())).unwrap();
}
