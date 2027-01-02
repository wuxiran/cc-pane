use super::*;
use crate::repository::{Database, TaskBindingRepository};

fn service() -> TaskBindingService {
    let db = Arc::new(Database::new_in_memory().expect("should create db"));
    TaskBindingService::new(Arc::new(TaskBindingRepository::new(db)))
}

fn create(
    service: &TaskBindingService,
    session_id: &str,
    role: TaskBindingRole,
    parent_id: Option<String>,
    metadata: Option<serde_json::Value>,
) -> TaskBinding {
    let created = service
        .create(CreateTaskBindingRequest {
            title: "评审".into(),
            role: Some(role),
            parent_id,
            plan_path: None,
            normalized_plan_path: None,
            prompt: Some("review".into()),
            session_id: Some(session_id.into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata,
        })
        .expect("create binding");
    service
        .update(
            &created.id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Running),
                ..Default::default()
            },
        )
        .expect("mark running")
}

fn top_level(service: &TaskBindingService, session_id: &str) -> TaskBinding {
    create(service, session_id, TaskBindingRole::Task, None, None)
}

fn status_of(service: &TaskBindingService, id: &str) -> TaskBindingStatus {
    service.get(id).unwrap().unwrap().status
}

#[test]
fn top_level_task_follows_its_session_turns() {
    let service = service();
    let binding = top_level(&service, "s1");

    let done = service
        .record_turn_outcome(
            "s1",
            TurnOutcome::Ended {
                summary: Some("  评审结论：修改后做。 ".into()),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(done.status, TaskBindingStatus::Completed);
    assert_eq!(
        done.completion_summary.as_deref(),
        Some("评审结论：修改后做。")
    );

    // 用户接着聊：回到 running；再以 API 错误收尾：failed。
    service
        .record_turn_outcome("s1", TurnOutcome::Resumed)
        .unwrap();
    assert_eq!(status_of(&service, &binding.id), TaskBindingStatus::Running);
    service
        .record_turn_outcome("s1", TurnOutcome::Failed)
        .unwrap();
    assert_eq!(status_of(&service, &binding.id), TaskBindingStatus::Failed);
}

#[test]
fn interrupted_turn_waits_instead_of_completing() {
    let service = service();
    let binding = top_level(&service, "s1");
    service
        .record_turn_outcome("s1", TurnOutcome::Interrupted)
        .unwrap();
    assert_eq!(status_of(&service, &binding.id), TaskBindingStatus::Waiting);
}

#[test]
fn workers_leaders_and_workflow_tasks_are_left_alone() {
    let service = service();
    let leader = create(&service, "lead", TaskBindingRole::Leader, None, None);
    let worker = create(
        &service,
        "w1",
        TaskBindingRole::Worker,
        Some(leader.id.clone()),
        None,
    );
    let parented_task = create(
        &service,
        "t-child",
        TaskBindingRole::Task,
        Some(leader.id.clone()),
        None,
    );
    let workflow = create(
        &service,
        "wf1",
        TaskBindingRole::Task,
        None,
        Some(serde_json::json!({"wf": {"workflowId": "w", "stageIndex": 0}})),
    );
    for session in ["lead", "w1", "t-child", "wf1"] {
        let outcome = TurnOutcome::Ended {
            summary: Some("done".into()),
        };
        assert!(service
            .record_turn_outcome(session, outcome)
            .unwrap()
            .is_none());
    }
    for id in [&leader.id, &worker.id, &parented_task.id, &workflow.id] {
        assert_eq!(status_of(&service, id), TaskBindingStatus::Running);
    }
}

#[test]
fn unknown_or_blank_sessions_are_ignored() {
    let service = service();
    assert!(service
        .record_turn_outcome("", TurnOutcome::Failed)
        .unwrap()
        .is_none());
    assert!(service
        .record_turn_outcome("nobody", TurnOutcome::Failed)
        .unwrap()
        .is_none());
}

#[test]
fn reconcile_closes_stale_top_level_tasks_by_session_state() {
    let service = service();
    let gone = top_level(&service, "gone");
    let idle = top_level(&service, "idle");
    let errored = top_level(&service, "err");
    let busy = top_level(&service, "busy");
    let worker_parent = create(&service, "lead", TaskBindingRole::Leader, None, None);
    let worker = create(
        &service,
        "w-gone",
        TaskBindingRole::Worker,
        Some(worker_parent.id.clone()),
        None,
    );
    let live = HashMap::from([
        ("idle".to_string(), LiveSessionState::Idle),
        ("err".to_string(), LiveSessionState::Error),
        ("busy".to_string(), LiveSessionState::Other),
        ("lead".to_string(), LiveSessionState::Other),
    ]);

    // 刚创建的都在宽限期内：一条不动。
    assert_eq!(
        service
            .reconcile_top_level_tasks(&live, chrono::Utc::now())
            .unwrap(),
        0
    );

    let later = chrono::Utc::now() + chrono::Duration::seconds(TOP_LEVEL_RECONCILE_GRACE_SECS + 5);
    assert_eq!(service.reconcile_top_level_tasks(&live, later).unwrap(), 3);
    assert_eq!(status_of(&service, &gone.id), TaskBindingStatus::Failed);
    assert_eq!(status_of(&service, &idle.id), TaskBindingStatus::Completed);
    assert_eq!(status_of(&service, &errored.id), TaskBindingStatus::Failed);
    assert_eq!(status_of(&service, &busy.id), TaskBindingStatus::Running);
    // 有 parent 的 worker 归 leader / 退出事件管，对账不碰。
    assert_eq!(status_of(&service, &worker.id), TaskBindingStatus::Running);
    // 再跑一遍不重复改。
    assert_eq!(service.reconcile_top_level_tasks(&live, later).unwrap(), 0);
}
