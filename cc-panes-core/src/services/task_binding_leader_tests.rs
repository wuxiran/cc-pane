use super::*;
use crate::repository::Database;
use serde_json::{json, Value};
use std::sync::Mutex;

#[derive(Default)]
struct RecordingEmitter(Mutex<Vec<Value>>);

impl EventEmitter for RecordingEmitter {
    fn emit(&self, _event: &str, payload: Value) -> anyhow::Result<()> {
        self.0.lock().unwrap().push(payload);
        Ok(())
    }
}

fn service() -> TaskBindingService {
    let db = Arc::new(Database::new_in_memory().unwrap());
    TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)))
}

fn request(session_id: &str) -> RegisterPlanLeaderRequest {
    serde_json::from_value(json!({
        "planPath": "D:/repo/.claude/plans/plan.md",
        "projectPath": "D:/repo",
        "sessionId": session_id
    }))
    .unwrap()
}

fn set_outcome(service: &TaskBindingService, id: &str, status: TaskBindingStatus) {
    service
        .update(
            id,
            UpdateTaskBindingRequest {
                status: Some(status),
                progress: Some(75),
                completion_summary: Some("previous attempt".into()),
                exit_code: Some(7),
                metadata: Some(json!({ "retained": true })),
                ..Default::default()
            },
        )
        .unwrap();
}

#[test]
fn leader_reregistration_restarts_terminal_bindings_and_preserves_children() {
    for status in [TaskBindingStatus::Failed, TaskBindingStatus::Completed] {
        for session_id in ["pty-original", "pty-replacement"] {
            let service = service();
            let first = service
                .register_plan_leader(request("pty-original"))
                .unwrap();
            set_outcome(&service, &first.id, status.clone());
            let worker = service
                .create(
                    serde_json::from_value(json!({
                        "title": "Worker", "role": "worker", "parentId": first.id,
                        "projectPath": "D:/repo", "sessionId": "pty-worker"
                    }))
                    .unwrap(),
                )
                .unwrap();
            let emitter = Arc::new(RecordingEmitter::default());
            service.set_emitter(emitter.clone());

            let restarted = service.register_plan_leader(request(session_id)).unwrap();

            assert_eq!(restarted.id, first.id);
            assert_eq!(restarted.created_at, first.created_at);
            assert_eq!(restarted.session_id.as_deref(), Some(session_id));
            assert_eq!(restarted.status, TaskBindingStatus::Running);
            assert_eq!(restarted.progress, 0);
            assert_eq!(restarted.exit_code, None);
            assert_eq!(restarted.completion_summary, None);
            assert_eq!(restarted.metadata, Some(json!({ "retained": true })));
            let persisted = service.get(&first.id).unwrap().unwrap();
            assert_eq!(
                serde_json::to_value(persisted).unwrap(),
                serde_json::to_value(&restarted).unwrap()
            );
            assert_eq!(service.query(TaskBindingQuery::default()).unwrap().total, 2);
            assert_eq!(
                service.get(&worker.id).unwrap().unwrap().parent_id,
                Some(first.id)
            );
            let events = emitter.0.lock().unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0]["op"], "register");
            assert_eq!(events[0]["binding"]["status"], "running");
        }
    }
}

#[test]
fn leader_reregistration_keeps_progress_for_the_same_active_session() {
    for status in [
        TaskBindingStatus::Pending,
        TaskBindingStatus::Running,
        TaskBindingStatus::Waiting,
    ] {
        let service = service();
        let first = service
            .register_plan_leader(request("pty-original"))
            .unwrap();
        service
            .update(
                &first.id,
                UpdateTaskBindingRequest {
                    status: Some(status),
                    progress: Some(42),
                    ..Default::default()
                },
            )
            .unwrap();

        let registered = service
            .register_plan_leader(request("pty-original"))
            .unwrap();

        assert_eq!(registered.id, first.id);
        assert_eq!(registered.status, TaskBindingStatus::Running);
        assert_eq!(registered.progress, 42);
        assert_eq!(registered.exit_code, None);
    }
}

#[test]
fn leader_reregistration_rebinds_a_session_without_accepting_its_late_exit() {
    let service = service();
    let first = service
        .register_plan_leader(request("pty-original"))
        .unwrap();
    set_outcome(&service, &first.id, TaskBindingStatus::Running);

    let restarted = service
        .register_plan_leader(request("pty-replacement"))
        .unwrap();

    assert_eq!(restarted.progress, 0);
    assert_eq!(restarted.exit_code, None);
    assert_eq!(restarted.completion_summary, None);
    assert!(service
        .record_terminal_exit("pty-original", 7)
        .unwrap()
        .is_none());
    assert_eq!(
        service.get(&first.id).unwrap().unwrap().status,
        TaskBindingStatus::Running
    );
}

#[test]
fn leader_reregistration_rejects_invalid_changes_without_resetting_the_result() {
    let service = service();
    let first = service
        .register_plan_leader(request("pty-original"))
        .unwrap();
    set_outcome(&service, &first.id, TaskBindingStatus::Failed);
    let before = service.get(&first.id).unwrap().unwrap();
    let emitter = Arc::new(RecordingEmitter::default());
    service.set_emitter(emitter.clone());
    let mut invalid = request("pty-replacement");
    invalid.title = Some("   ".into());

    assert!(service.register_plan_leader(invalid).is_err());

    let after = service.get(&first.id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(after).unwrap()
    );
    assert!(emitter.0.lock().unwrap().is_empty());
}

fn session_leader(session_id: &str) -> SessionLeaderRequest {
    SessionLeaderRequest {
        session_id: session_id.to_string(),
        project_path: "D:/repo".to_string(),
        workspace_name: Some("ws".to_string()),
        cli_tool: Some("codex".to_string()),
    }
}

/// parentSessionId 只带会话时（docs/121 2.8b）：会话已有绑定就原样复用（不改角色）；没有就
/// 登记一个 running 的 leader，再调用返回同一条，不重复登记。
#[test]
fn session_leader_reuses_the_session_binding_or_registers_one_leader() {
    let service = service();
    let plan_leader = service.register_plan_leader(request("pty-plan")).unwrap();
    let reused = service
        .find_or_register_session_leader(session_leader(" pty-plan "))
        .unwrap();
    assert_eq!(reused.id, plan_leader.id);

    let task = service
        .create(
            serde_json::from_value(json!({
                "title": "Task", "projectPath": "D:/repo", "sessionId": "pty-task"
            }))
            .unwrap(),
        )
        .unwrap();
    let reused = service
        .find_or_register_session_leader(session_leader("pty-task"))
        .unwrap();
    assert_eq!(reused.id, task.id);
    assert_eq!(reused.role, TaskBindingRole::Task);

    let emitter = Arc::new(RecordingEmitter::default());
    service.set_emitter(emitter.clone());
    let leader = service
        .find_or_register_session_leader(session_leader("pty-fresh"))
        .unwrap();
    assert_eq!(leader.role, TaskBindingRole::Leader);
    assert_eq!(leader.status, TaskBindingStatus::Running);
    assert_eq!(leader.session_id.as_deref(), Some("pty-fresh"));
    assert_eq!(leader.parent_id, None);
    assert_eq!(leader.plan_path, None);
    assert_eq!(leader.workspace_name.as_deref(), Some("ws"));
    assert_eq!(leader.cli_tool, "codex");
    assert!(!emitter.0.lock().unwrap().is_empty(), "登记要发变更事件");
    let again = service
        .find_or_register_session_leader(session_leader("pty-fresh"))
        .unwrap();
    assert_eq!(again.id, leader.id);

    assert!(service
        .find_or_register_session_leader(session_leader("  "))
        .is_err());
}

#[test]
fn read_only_leader_is_explicit_scoped_and_released_on_completion() {
    let svc = service();
    let mut req = request("leader");
    let ordinary = svc.register_plan_leader(req.clone()).unwrap();
    assert!(svc.read_only_leader("leader").unwrap().is_none());
    req.metadata = Some(json!({"readOnly":true}));
    let leader = svc.register_plan_leader(req).unwrap();
    assert_eq!(ordinary.id, leader.id);
    assert_eq!(
        svc.read_only_leader("leader").unwrap(),
        Some(leader.id.clone())
    );
    assert!(svc.read_only_leader("other").unwrap().is_none());
    set_outcome(&svc, &leader.id, TaskBindingStatus::Completed);
    assert!(svc.read_only_leader("leader").unwrap().is_none());
}
