//! Two writers on one file-backed DB (docs/123 S3). Each `TaskBindingService` here has
//! its own `Database`, so its own connection and its own `update_lock`, exactly like
//! the desktop and cc-panes-web processes. Only SQLite can serialize them.
//!
//! Every test runs a deterministic phase first: a third connection holds the write
//! lock while both services start their update, then releases it. A read taken
//! outside the write transaction happens while the lock is held, so both callers
//! read the same old row. The stress rounds after that add unsynchronized timing.
use super::*;
use crate::repository::Database;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, Mutex};
use std::time::Duration;

const HOLD: Duration = Duration::from_millis(300);

fn open(path: &Path) -> TaskBindingService {
    let db = Arc::new(Database::new(path.to_path_buf()).unwrap());
    TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)))
}

fn pair() -> (tempfile::TempDir, [TaskBindingService; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let first = open(&path);
    let second = open(&path);
    (dir, [first, second])
}

fn create(service: &TaskBindingService, value: serde_json::Value) -> TaskBinding {
    let mut request = json!({ "title": "Task", "projectPath": "D:/repo" });
    request
        .as_object_mut()
        .unwrap()
        .extend(value.as_object().unwrap().clone());
    service
        .create(serde_json::from_value(request).unwrap())
        .unwrap()
}

fn status(status: TaskBindingStatus) -> UpdateTaskBindingRequest {
    UpdateTaskBindingRequest {
        status: Some(status),
        ..Default::default()
    }
}

/// Run `work(service, n)` on `per_service` threads per service while a third
/// connection holds the write lock for [`HOLD`], then release it.
fn contended<F>(dir: &tempfile::TempDir, services: &[TaskBindingService; 2], per: usize, work: F)
where
    F: Fn(&TaskBindingService, usize) + Sync,
{
    let blocker = rusqlite::Connection::open(dir.path().join("data.db")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::thread::scope(|scope| {
        for n in 0..per * 2 {
            let service = &services[n % 2];
            let work = &work;
            scope.spawn(move || work(service, n));
        }
        std::thread::sleep(HOLD);
        blocker.execute_batch("COMMIT").unwrap();
    });
}

/// Same as [`contended`] without the blocker: all threads start on a barrier.
fn raced<F>(services: &[TaskBindingService; 2], per: usize, work: F)
where
    F: Fn(&TaskBindingService, usize) + Sync,
{
    let barrier = Barrier::new(per * 2);
    std::thread::scope(|scope| {
        for n in 0..per * 2 {
            let (service, barrier, work) = (&services[n % 2], &barrier, &work);
            scope.spawn(move || {
                barrier.wait();
                work(service, n);
            });
        }
    });
}

#[test]
fn two_writers_observe_each_status_transition_exactly_once() {
    let (dir, services) = pair();
    let binding = create(&services[0], json!({}));
    let transitions = AtomicUsize::new(0);
    let work = |service: &TaskBindingService, _: usize| {
        let (old, updated) = service
            .update_returning_previous_status(&binding.id, status(TaskBindingStatus::Completed))
            .unwrap();
        assert_eq!(updated.status, TaskBindingStatus::Completed);
        if old != Some(TaskBindingStatus::Completed) {
            transitions.fetch_add(1, Ordering::SeqCst);
        }
    };
    services[0]
        .update(&binding.id, status(TaskBindingStatus::Running))
        .unwrap();
    contended(&dir, &services, 2, work);
    assert_eq!(transitions.swap(0, Ordering::SeqCst), 1, "held lock");
    for round in 0..30 {
        services[round % 2]
            .update(&binding.id, status(TaskBindingStatus::Running))
            .unwrap();
        raced(&services, 2, work);
        assert_eq!(transitions.swap(0, Ordering::SeqCst), 1, "round {round}");
    }
}

#[test]
fn two_writers_neither_lose_nor_duplicate_report_revisions() {
    let (dir, services) = pair();
    let binding = create(&services[0], json!({}));
    let seen = Mutex::new(Vec::new());
    let notified = AtomicUsize::new(0);
    let report = |summary: String| UpdateTaskBindingRequest {
        status: Some(TaskBindingStatus::Completed),
        completion_summary: Some(summary),
        ..Default::default()
    };
    let mut expected_total = 0;
    for phase in 0..6 {
        // Distinct results: every call is a new report.
        let distinct = |service: &TaskBindingService, n: usize| {
            let summary = format!("p{phase}-r{n}");
            let (old, updated) = service
                .update_returning_previous_report_revision(&binding.id, report(summary.clone()))
                .unwrap();
            assert_eq!(updated.completion_summary, Some(summary));
            seen.lock()
                .unwrap()
                .push((old.unwrap(), updated.report_revision));
        };
        if phase == 0 {
            contended(&dir, &services, 3, distinct);
        } else {
            raced(&services, 3, distinct);
        }
        let mut pairs = std::mem::take(&mut *seen.lock().unwrap());
        pairs.sort();
        let expected: Vec<_> = (expected_total..expected_total + 6)
            .map(|rev| (rev, rev + 1))
            .collect();
        assert_eq!(pairs, expected, "phase {phase}");
        expected_total += 6;
        let row = services[1].get(&binding.id).unwrap().unwrap();
        assert_eq!(row.report_revision, expected_total, "phase {phase}");
    }

    // Identical results: exactly one caller sees the revision move and notifies.
    let same = |service: &TaskBindingService, _: usize| {
        let (old, updated) = service
            .update_returning_previous_report_revision(&binding.id, report("same".into()))
            .unwrap();
        if old != Some(updated.report_revision) {
            notified.fetch_add(1, Ordering::SeqCst);
        }
    };
    contended(&dir, &services, 3, same);
    assert_eq!(notified.swap(0, Ordering::SeqCst), 1, "held lock");
    for round in 0..10 {
        services[0]
            .update(&binding.id, report(format!("reset{round}")))
            .unwrap();
        raced(&services, 3, same);
        assert_eq!(notified.swap(0, Ordering::SeqCst), 1, "round {round}");
    }
}

#[test]
fn two_writers_report_an_unreported_exit_once() {
    let (dir, services) = pair();
    let fired = Arc::new(AtomicUsize::new(0));
    for service in &services {
        let fired = fired.clone();
        service.set_unreported_exit_observer(
            "test",
            Arc::new(move |_: &TaskBinding| {
                fired.fetch_add(1, Ordering::SeqCst);
            }),
        );
    }
    let parent = create(&services[0], json!({ "sessionId": "pty-leader" }));
    for round in 0..10 {
        let session = format!("pty-child-{round}");
        let child = create(
            &services[0],
            json!({ "parentId": parent.id, "sessionId": session }),
        );
        services[1]
            .update(&child.id, status(TaskBindingStatus::Running))
            .unwrap();
        let exit = |service: &TaskBindingService, n: usize| {
            let updated = service
                .record_terminal_exit(&session, n as i32)
                .unwrap()
                .unwrap();
            assert_eq!(updated.status, TaskBindingStatus::Failed);
        };
        if round == 0 {
            contended(&dir, &services, 1, exit);
        } else {
            raced(&services, 1, exit);
        }
        assert_eq!(fired.swap(0, Ordering::SeqCst), 1, "round {round}");
    }
}

#[test]
fn two_writers_keep_every_metadata_merge() {
    let (dir, services) = pair();
    let binding = create(&services[0], json!({ "metadata": { "keep": true } }));
    let append = |service: &TaskBindingService, n: usize| {
        service
            .append_metadata_array_item(&binding.id, "items", json!(n), 1000)
            .unwrap();
        service
            .update_patch(
                &binding.id,
                json!({ "metadata": { "patched": { n.to_string(): n } } }),
            )
            .unwrap();
    };
    contended(&dir, &services, 3, append);
    raced(&services, 3, append);
    let metadata = services[1]
        .get(&binding.id)
        .unwrap()
        .unwrap()
        .metadata
        .unwrap();
    let mut items: Vec<u64> = metadata["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_u64().unwrap())
        .collect();
    items.sort();
    assert_eq!(items, [0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5]);
    assert_eq!(metadata["patched"].as_object().unwrap().len(), 6);
    assert_eq!(metadata["keep"], true);
}
