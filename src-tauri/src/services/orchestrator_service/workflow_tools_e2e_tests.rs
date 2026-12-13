//! 阶段 2.6：workflow 工具经 `AppState::for_test` 端到端——`WorkflowService` 是惰性服务，
//! 未注册时报不可用、之后注册即被下一次调用拿到；进入审批点时经通知端口发 `source = "workflow"`。
use super::super::test_support::*;
use super::*;
use cc_panes_core::services::workflow_driver::{advance_one, WORKFLOW_CHANGED_EVENT};

fn in_memory_workflow_service() -> Arc<WorkflowService> {
    let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
    Arc::new(WorkflowService::new(Arc::new(
        cc_panes_core::repository::WorkflowRepository::new(db),
    )))
}

fn registered_project(app: &TestApp) -> String {
    let project = app.data_dir().join("repo");
    std::fs::create_dir_all(&project).expect("project dir");
    let project = project.to_string_lossy().to_string();
    let workspaces = &app.state.workspace_service;
    workspaces
        .create_workspace("alpha", None)
        .expect("workspace");
    workspaces.add_project("alpha", &project).expect("project");
    project
}

#[tokio::test]
async fn workflow_service_registered_later_is_picked_up_and_approval_notifies_as_workflow() {
    let slot: LateSlot<WorkflowService> = LateSlot::default();
    let mut app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    app.state.late_services.workflow = slot.late();
    let project = registered_project(&app);
    let handler = McpToolHandler::new(app.state.clone());

    // 尚未注册：报不可用，不缓存这次缺失。
    let missing = handler
        .get_workflow_status(Parameters(McpWorkflowIdParams {
            workflow_id: "wf-x".to_string(),
        }))
        .await;
    assert_eq!(missing, "错误: workflow service unavailable");
    assert_eq!(slot.resolutions(), 1);

    // 随后注册：同一个 handler（同一份 LateServices）的下一次调用就能拿到。
    let service = in_memory_workflow_service();
    slot.register(service.clone());
    let params: McpCreateWorkflowParams = serde_json::from_value(json!({
        "projectPath": project,
        "title": "Ship it",
        "stages": [{ "key": "gate", "requiresApproval": true,
                     "tasks": [{ "key": "x", "prompt": "do it" }] }],
    }))
    .expect("params");
    let created = handler
        .create_workflow(Parameters(params), Extensions::default())
        .await;
    let created: Value = serde_json::from_str(&created)
        .unwrap_or_else(|_| panic!("create_workflow failed: {created}"));
    let workflow_id = created["workflowId"]
        .as_str()
        .expect("workflowId")
        .to_string();
    assert!(service.get(&workflow_id).expect("get").is_some());

    // 驱动器推进一步：第一阶段进入审批，通知走端口且 source 为 "workflow"，不派发任务。
    advance_one(
        &desktop_workflow_driver(&app.state, service.clone()),
        &workflow_id,
    )
    .await;
    let calls = app.notifier.calls.lock().unwrap().clone();
    assert_eq!(
        calls,
        vec![NotifierCall::Trigger {
            kind: "workflow_approval".to_string(),
            source: Some("workflow".to_string()),
        }]
    );
    assert!(app
        .ui
        .emitted()
        .iter()
        .any(|emit| emit.event == WORKFLOW_CHANGED_EVENT));
}
