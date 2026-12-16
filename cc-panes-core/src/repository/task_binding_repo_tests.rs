use super::*;
use crate::repository::Database;
include!("task_binding_report_revision_tests.rs");

fn repo() -> TaskBindingRepository {
    TaskBindingRepository::new(Arc::new(
        Database::new_in_memory().expect("should create in-memory db"),
    ))
}

fn binding(id: &str, role: TaskBindingRole) -> TaskBinding {
    TaskBinding {
        id: id.to_string(),
        title: format!("binding-{id}"),
        role,
        parent_id: None,
        plan_path: Some("D:/repo/.claude/plans/plan.md".into()),
        normalized_plan_path: Some("d:/repo/.claude/plans/plan.md".into()),
        prompt: Some("prompt".into()),
        session_id: Some(format!("pty-{id}")),
        resume_id: Some(format!("resume-{id}")),
        pane_id: Some(format!("pane-{id}")),
        tab_id: Some(format!("tab-{id}")),
        todo_id: None,
        project_path: "D:/repo".into(),
        workspace_name: Some("workspace".into()),
        cli_tool: "claude".into(),
        status: TaskBindingStatus::Pending,
        report_revision: 0,
        progress: 0,
        completion_summary: None,
        exit_code: None,
        sort_order: 0,
        worker_kind: None,
        metadata: Some(serde_json::json!({ "planHash": "hash" })),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }
}

#[test]
fn test_round_trip_with_plan_fields() {
    let repo = repo();
    let binding = binding("leader", TaskBindingRole::Leader);

    repo.insert(&binding).expect("insert");
    let loaded = repo
        .get("leader")
        .expect("get")
        .expect("binding should exist");

    assert_eq!(loaded.role, TaskBindingRole::Leader);
    assert_eq!(
        loaded.normalized_plan_path.as_deref(),
        Some("d:/repo/.claude/plans/plan.md")
    );
    assert_eq!(loaded.resume_id.as_deref(), Some("resume-leader"));
    assert_eq!(
        loaded.metadata.as_ref().and_then(|v| v.get("planHash")),
        Some(&serde_json::json!("hash"))
    );
}

#[test]
fn test_find_leader_by_plan_ignores_workers() {
    let repo = repo();
    let leader = binding("leader", TaskBindingRole::Leader);
    let mut worker = binding("worker", TaskBindingRole::Worker);
    worker.parent_id = Some("leader".into());

    repo.insert(&worker).expect("insert worker");
    repo.insert(&leader).expect("insert leader");

    let found = repo
        .find_leader_by_plan("d:/repo/.claude/plans/plan.md", Some("D:/repo"))
        .expect("find")
        .expect("leader should exist");
    assert_eq!(found.id, "leader");
}

#[test]
fn test_find_workers_of_parent() {
    let repo = repo();
    let leader = binding("leader", TaskBindingRole::Leader);
    let mut worker = binding("worker", TaskBindingRole::Worker);
    worker.parent_id = Some("leader".into());

    repo.insert(&leader).expect("insert leader");
    repo.insert(&worker).expect("insert worker");

    let workers = repo.find_workers_of("leader").expect("workers");
    assert_eq!(workers.len(), 1);
    assert_eq!(workers[0].id, "worker");
}
