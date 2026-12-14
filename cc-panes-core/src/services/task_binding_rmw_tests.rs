//! Characterization of the TaskBinding read-modify-write paths inside one process
//! (docs/123 S3). These pin the returned previous values, notify-once semantics,
//! report-revision increments and the order of events and observer callbacks, so
//! moving the read-modify-write into a SQL transaction cannot change them.
use super::*;
use crate::repository::Database;
use serde_json::{json, Value};
use std::sync::Mutex;

/// One ordered log shared by the emitter and every observer.
type Log = Arc<Mutex<Vec<String>>>;

struct LogEmitter(Log);

impl EventEmitter for LogEmitter {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        let binding = &payload["binding"];
        self.0.lock().unwrap().push(format!(
            "{event}:{}:{}:{}:{}",
            payload["op"].as_str().unwrap_or_default(),
            payload["id"].as_str().unwrap_or_default(),
            binding["status"].as_str().unwrap_or("-"),
            binding["reportRevision"]
                .as_i64()
                .map_or("-".to_string(), |rev| rev.to_string()),
        ));
        Ok(())
    }
}

fn logged_service() -> (TaskBindingService, Log) {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let service = TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)));
    let log: Log = Arc::default();
    service.set_emitter(Arc::new(LogEmitter(log.clone())));
    let sink = log.clone();
    service.set_terminal_observer(Arc::new(move |binding: &TaskBinding| {
        sink.lock()
            .unwrap()
            .push(format!("terminal:{}", binding.id));
    }));
    let sink = log.clone();
    service.set_unreported_exit_observer(
        "test",
        Arc::new(move |binding: &TaskBinding| {
            sink.lock()
                .unwrap()
                .push(format!("unreported:{}", binding.id));
        }),
    );
    (service, log)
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

fn status(status: TaskBindingStatus) -> UpdateTaskBindingRequest {
    UpdateTaskBindingRequest {
        status: Some(status),
        ..Default::default()
    }
}

fn row(service: &TaskBindingService, id: &str) -> Value {
    json!(service.get(id).unwrap().unwrap())
}

fn take(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.lock().unwrap())
}

#[test]
fn previous_status_is_the_value_each_call_replaced() {
    let (service, log) = logged_service();
    let binding = create(&service, json!({}));
    take(&log);
    let steps = [
        (TaskBindingStatus::Running, TaskBindingStatus::Pending),
        (TaskBindingStatus::Running, TaskBindingStatus::Running),
        (TaskBindingStatus::Completed, TaskBindingStatus::Running),
        (TaskBindingStatus::Failed, TaskBindingStatus::Completed),
    ];
    for (next, previous) in steps {
        let (old, updated) = service
            .update_returning_previous_status(&binding.id, status(next.clone()))
            .unwrap();
        assert_eq!(old, Some(previous));
        assert_eq!(updated.status, next);
        assert_eq!(row(&service, &binding.id), json!(updated));
    }
    // One update event per call, in call order; no parent, so no terminal observer.
    let id = &binding.id;
    assert_eq!(
        take(&log),
        vec![
            format!("task-binding-changed:update:{id}:running:1"),
            format!("task-binding-changed:update:{id}:running:1"),
            format!("task-binding-changed:update:{id}:completed:2"),
            format!("task-binding-changed:update:{id}:failed:3"),
        ]
    );
}

#[test]
fn previous_status_of_a_missing_binding_is_an_error_without_events() {
    let (service, log) = logged_service();
    let error = service
        .update_returning_previous_status("missing", status(TaskBindingStatus::Completed))
        .unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
    assert!(take(&log).is_empty());
}

#[test]
fn invalid_update_neither_writes_nor_emits() {
    let (service, log) = logged_service();
    let binding = create(&service, json!({}));
    take(&log);
    let request = UpdateTaskBindingRequest {
        status: Some(TaskBindingStatus::Completed),
        progress: Some(101),
        ..Default::default()
    };
    assert!(service
        .update_returning_previous_status(&binding.id, request.clone())
        .is_err());
    assert!(service
        .update_returning_previous_report_revision(&binding.id, request)
        .is_err());
    assert!(service
        .update_patch(&binding.id, json!({ "title": "  " }))
        .is_err());
    assert_eq!(row(&service, &binding.id), json!(binding));
    assert!(take(&log).is_empty());
}

#[test]
fn previous_report_revision_drives_notify_once() {
    let (service, log) = logged_service();
    let binding = create(&service, json!({}));
    take(&log);
    let completed = |summary: &str| UpdateTaskBindingRequest {
        status: Some(TaskBindingStatus::Completed),
        completion_summary: Some(summary.into()),
        ..Default::default()
    };
    let title = UpdateTaskBindingRequest {
        title: Some("renamed".into()),
        ..Default::default()
    };
    // (request, expected previous, expected new): the caller notifies iff they differ.
    let steps = [
        (completed("done"), 0, 1),
        (completed("done"), 1, 1),
        (title, 1, 1),
        (completed("corrected"), 1, 2),
    ];
    for (request, previous, revision) in steps {
        let (old, updated) = service
            .update_returning_previous_report_revision(&binding.id, request)
            .unwrap();
        assert_eq!((old, updated.report_revision), (Some(previous), revision));
        assert_eq!(row(&service, &binding.id), json!(updated));
    }
    assert_eq!(take(&log).len(), 4);
    assert!(service
        .update_returning_previous_report_revision("missing", status(TaskBindingStatus::Failed))
        .is_err());
    assert!(take(&log).is_empty());
}

#[test]
fn child_updates_emit_before_the_terminal_observer() {
    let (service, log) = logged_service();
    let parent = create(&service, json!({ "sessionId": "pty-leader" }));
    let child = create(
        &service,
        json!({ "parentId": parent.id, "sessionId": "pty-child" }),
    );
    take(&log);
    let id = &child.id;

    service
        .update_returning_previous_status(id, status(TaskBindingStatus::Running))
        .unwrap();
    service
        .update_returning_previous_report_revision(id, status(TaskBindingStatus::Completed))
        .unwrap();
    assert_eq!(
        take(&log),
        vec![
            format!("task-binding-changed:update:{id}:running:1"),
            format!("task-binding-changed:update:{id}:completed:2"),
            format!("terminal:{id}"),
        ]
    );

    service
        .update_patch(id, json!({ "status": "running", "metadata": { "a": 1 } }))
        .unwrap();
    service
        .append_metadata_array_item(id, "items", json!(1), 4)
        .unwrap();
    let exited = service
        .record_terminal_exit("pty-child", 3)
        .unwrap()
        .unwrap();
    assert_eq!(exited.status, TaskBindingStatus::Failed);
    // A second exit event neither flips status nor re-notifies.
    service.record_terminal_exit("pty-child", 3).unwrap();
    assert_eq!(
        take(&log),
        vec![
            format!("task-binding-changed:update:{id}:running:3"),
            format!("task-binding-changed:update:{id}:running:3"),
            format!("task-binding-changed:update:{id}:failed:4"),
            format!("terminal:{id}"),
            format!("unreported:{id}"),
        ]
    );
}

#[test]
fn patch_and_append_merge_into_the_current_row() {
    let (service, _log) = logged_service();
    let binding = create(&service, json!({ "metadata": { "keep": true } }));
    service
        .update_patch(&binding.id, json!({ "metadata": { "nested": { "x": 1 } } }))
        .unwrap();
    for item in 0..3 {
        service
            .append_metadata_array_item(&binding.id, "items", json!(item), 2)
            .unwrap();
    }
    let updated = service
        .update_patch(&binding.id, json!({ "metadata": { "keep": null } }))
        .unwrap();
    assert_eq!(
        updated.metadata,
        Some(json!({ "nested": { "x": 1 }, "items": [1, 2] }))
    );
}

#[test]
fn leader_registration_emits_only_register() {
    let (service, log) = logged_service();
    let request = |session: &str| -> RegisterPlanLeaderRequest {
        serde_json::from_value(json!({
            "planPath": "D:/repo/.claude/plans/plan.md",
            "projectPath": "D:/repo",
            "sessionId": session
        }))
        .unwrap()
    };
    let first = service.register_plan_leader(request("pty-a")).unwrap();
    assert_eq!(first.status, TaskBindingStatus::Running);
    let again = service.register_plan_leader(request("pty-b")).unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.session_id.as_deref(), Some("pty-b"));
    let id = &first.id;
    assert_eq!(
        take(&log),
        vec![
            format!("task-binding-changed:register:{id}:running:1"),
            format!("task-binding-changed:register:{id}:running:2"),
        ]
    );
}

#[test]
fn concurrent_callers_in_one_process_see_each_transition_once() {
    let (service, _log) = logged_service();
    let binding = create(&service, json!({}));
    for _round in 0..20 {
        service
            .update(&binding.id, status(TaskBindingStatus::Running))
            .unwrap();
        let barrier = std::sync::Barrier::new(4);
        let transitions = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    barrier.wait();
                    let (old, _) = service
                        .update_returning_previous_status(
                            &binding.id,
                            status(TaskBindingStatus::Completed),
                        )
                        .unwrap();
                    if old != Some(TaskBindingStatus::Completed) {
                        transitions.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                });
            }
        });
        assert_eq!(transitions.into_inner(), 1);
    }
}
