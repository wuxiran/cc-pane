use super::*;
use cc_panes_core::models::workflow::WorkflowTaskSpec;

fn job(spec: WorkflowTaskSpec) -> DispatchJob {
    DispatchJob {
        workflow_id: "wf".into(),
        stage_index: 1,
        stage_key: "impl".into(),
        task_key: "rust".into(),
        prompt: "rendered".into(),
        spec,
        claim_generation: 1,
        lease_epoch: None,
    }
}

#[test]
fn workflow_jobs_dispatch_through_the_durable_path_with_a_receipt() {
    let launch = launch_params_for(&job(WorkflowTaskSpec {
        key: "rust".into(),
        prompt: "template".into(),
        project_path: Some("/repo".into()),
        cli_tool: Some("codex".into()),
        result_schema: Some(json!({"type": "object"})),
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(launch.parent_binding_id.as_deref(), Some("wf"));
    assert_eq!(launch.prompt.as_deref(), Some("rendered"));
    assert_eq!(launch.title.as_deref(), Some("impl · rust"));
    assert_eq!(launch.cli_tool.as_deref(), Some("codex"));
    assert_eq!(launch.result_schema, Some(json!({"type": "object"})));
    assert_eq!(
        launch.dispatch_origin,
        Some(cc_panes_core::models::TaskDispatchOrigin::Workflow)
    );
    assert_eq!(
        launch.binding_metadata.unwrap()["workflowTask"],
        json!({"workflowId": "wf", "stageIndex": 1, "taskKey": "rust", "claimGeneration": 1})
    );
    assert!(launch_params_for(&job(WorkflowTaskSpec::default())).is_err());
}

#[test]
fn dispatch_without_schema_is_unchanged() {
    let mut launch: McpLaunchTaskParams =
        serde_json::from_value(json!({"projectPath": "/repo", "prompt": "hi"})).unwrap();
    assert!(check_result_schema(&launch).is_ok());
    append_result_instruction(&mut launch, "b1");
    assert_eq!(launch.prompt.as_deref(), Some("hi"));
    let envelope: TaskDispatchEnvelope = serde_json::from_value(json!({
        "version": 1, "taskId": "t", "mode": "prompt", "resolvedCliTool": "claude",
        "projectPath": "/repo",
        "mcp": {"supported": true, "canControlOrchestration": true, "canReportResult": true}
    }))
    .unwrap();
    assert_eq!(
        dispatch_binding_metadata_with(&envelope, None, None),
        dispatch_binding_metadata(&envelope)
    );
}

#[test]
fn schema_dispatch_appends_instruction_and_records_schema() {
    let mut launch: McpLaunchTaskParams = serde_json::from_value(json!({
        "projectPath": "/repo", "prompt": "hi", "resultSchema": {"type": "object"}
    }))
    .unwrap();
    append_result_instruction(&mut launch, "b1");
    let prompt = launch.prompt.clone().unwrap();
    assert!(prompt.starts_with("hi\n\n---\n"));
    assert!(prompt.contains("id=\"b1\""));
    let bad: McpLaunchTaskParams = serde_json::from_value(json!({
        "projectPath": "/repo", "prompt": "hi", "resultSchema": "string"
    }))
    .unwrap();
    assert!(check_result_schema(&bad).is_err());
}

#[test]
fn report_line_carries_the_structured_result() {
    let mut worker: TaskBinding = serde_json::from_value(json!({
        "id": "w", "title": "t", "role": "worker", "projectPath": "/repo", "cliTool": "codex",
        "status": "completed", "progress": 100, "sortOrder": 0,
        "createdAt": "now", "updatedAt": "now"
    }))
    .unwrap();
    assert_eq!(
        worker_report_line(&worker, "ok"),
        "[worker-report] id=w status=completed summary=ok"
    );
    worker.metadata = Some(json!({"result": {"pr": 7}}));
    assert!(worker_report_line(&worker, "ok").ends_with(r#" result={"pr":7}"#));
}

#[test]
fn response_binding_id_is_extracted_only_from_success_json() {
    assert_eq!(
        binding_id_from_response(r#"{"bindingId":"b"}"#).as_deref(),
        Some("b")
    );
    assert!(binding_id_from_response("错误: 项目未注册").is_none());
}

#[test]
fn default_project_fills_only_missing_paths() {
    let stages: Vec<WorkflowStageSpec> = serde_json::from_value(json!([{"key": "s", "tasks": [
        {"key": "a", "prompt": "a"}, {"key": "b", "prompt": "b", "projectPath": "/other"}
    ]}]))
    .unwrap();
    let filled = with_default_project(stages, "/repo");
    assert_eq!(filled[0].tasks[0].project_path.as_deref(), Some("/repo"));
    assert_eq!(filled[0].tasks[1].project_path.as_deref(), Some("/other"));
}

#[test]
fn status_json_omits_prompts() {
    let request: CreateWorkflowRequest = serde_json::from_value(json!({
        "workflowId": "wf",
        "stages": [{"key": "s", "requiresApproval": true, "tasks": [{"key": "a", "prompt": "secret prompt"}]}]
    }))
    .unwrap();
    let workflow = workflow_engine::initial_workflow(&request, "t0");
    let text = workflow_status_json(&workflow).to_string();
    assert!(!text.contains("secret prompt"));
    assert!(text.contains(r#""requiresApproval":true"#));
}
