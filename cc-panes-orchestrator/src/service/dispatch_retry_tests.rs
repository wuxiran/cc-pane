use super::*;

fn failed_binding() -> TaskBinding {
    serde_json::from_value(json!({
        "id":"failed", "title":"implement", "role":"worker", "projectPath":"/repo", "cliTool":"codex",
        "status":"failed", "progress":0, "sortOrder":0, "createdAt":"now", "updatedAt":"now",
        "prompt":"original task", "metadata":{"dispatchEnvelope":{
            "version":1,"taskId":"old-task","bindingId":"failed","mode":"prompt","resolvedCliTool":"codex",
            "projectPath":"/repo","workspaceName":"workspace","profileId":"profile","runtimeKind":"wsl",
            "cwd":"/repo/subdir","permissionMode":"default","modelId":"chosen-model","effort":"xhigh",
            "providerId":"provider","providerAccountId":"work","providerSelection":"explicit",
            "parentBindingId":"leader","parentSessionId":"old-parent-pty",
            "mcp":{"supported":true,"canControlOrchestration":true,"canReportResult":true}
        }}
    })).unwrap()
}

#[test]
fn retry_retains_configuration_and_gets_fresh_dispatch_ids() {
    let binding = failed_binding();
    let retry = retry_params(&binding).unwrap();
    assert_eq!(retry.runtime_kind.as_deref(), Some("wsl"));
    assert_eq!(retry.profile_id.as_deref(), Some("profile"));
    assert_eq!(retry.cwd.as_deref(), Some("/repo/subdir"));
    assert_eq!(retry.model_id.as_deref(), Some("chosen-model"));
    assert_eq!(retry.effort.as_deref(), Some("xhigh"));
    assert_eq!(retry.permission_mode.as_deref(), Some("default"));
    assert_eq!(retry.provider_id.as_deref(), Some("provider"));
    assert_eq!(retry.provider_account_id.as_deref(), Some("work"));
    assert_eq!(retry.provider_selection.as_deref(), Some("explicit"));
    assert_eq!(retry.parent_binding_id.as_deref(), Some("leader"));
    assert!(retry.parent_session_id.is_none());
    assert!(retry.inherited_parent_tab_id.is_none());
    assert!(retry.dispatch_binding_id.is_none());
    assert!(retry.dispatch_task_id.is_none());
    assert_eq!(retry.prompt.as_deref(), Some("original task"));
    let plan = TaskDispatchService::default()
        .plan(TaskDispatchRequest {
            cli_tool: retry.cli_tool,
            project_path: retry.project_path,
            prompt: retry.prompt,
            ..Default::default()
        })
        .unwrap();
    assert_ne!(plan.envelope.task_id, "old-task");
    assert!(plan.envelope.binding_id.is_none());
}

/// docs/123 S4 review SHOULD-FIX 6 (round 2): only a child dispatched under an
/// enforced lease (stamped `leaseEpoch`), without a session, whose recovery
/// ownership was recorded, is refused. Summary text never decides, and an
/// unstamped child (enforcement off) retries exactly as on dev.
#[test]
fn retry_refuses_only_recovery_owned_workflow_children() {
    let mut owned = failed_binding();
    owned.completion_summary = Some("错误: workflow claim lost before launch".into());
    owned.metadata.as_mut().unwrap()["workflowTask"] = json!({
        "workflowId": "wf", "stageIndex": 0, "taskKey": "x", "claimGeneration": 1,
        "leaseEpoch": 2, "recovery": {"reason": "receiptNotCommitted", "leaseEpoch": 2}
    });
    let error = retry_params(&owned).unwrap_err();
    assert!(error.contains("recovered by its workflow"), "{error}");

    // Same child with a session: not recovery's.
    let mut with_session = owned.clone();
    with_session.session_id = Some("s".into());
    assert!(retry_params(&with_session).is_ok());

    // Stamped but no recorded ownership (an ordinary failure): retryable.
    let mut ordinary = owned.clone();
    ordinary.metadata.as_mut().unwrap()["workflowTask"]
        .as_object_mut()
        .unwrap()
        .remove("recovery");
    ordinary.completion_summary = Some("错误: [LAUNCH_FENCED] epoch=2 launch fenced x".into());
    assert!(retry_params(&ordinary).is_ok());

    // Enforcement off: unstamped workflow child, whatever its text says.
    let mut off = failed_binding();
    off.metadata.as_mut().unwrap()["workflowTask"] =
        json!({"workflowId": "wf", "stageIndex": 0, "taskKey": "x", "claimGeneration": 1});
    for summary in [
        "workflow receipt never committed (x)",
        "错误: [LAUNCH_FENCED] epoch=1 launch fenced x",
        "错误: workflow claim lost before launch",
    ] {
        off.completion_summary = Some(summary.into());
        assert!(retry_params(&off).is_ok(), "{summary}");
    }
}

#[test]
fn retry_keeps_the_original_dispatcher_tab() {
    let mut binding = failed_binding();
    binding.metadata.as_mut().unwrap()["dispatchEnvelope"]["parentTabId"] = json!("tab-master");
    let retry = retry_params(&binding).unwrap();
    assert_eq!(retry.inherited_parent_tab_id.as_deref(), Some("tab-master"));
    assert_eq!(
        retry.dispatch_origin,
        Some(cc_panes_core::models::TaskDispatchOrigin::Retry)
    );
}

/// 旧信封只有 parentSessionId（调用方归属，或修复前没挂上父任务的显式值）：重派只把它当
/// 归属带过去，不当显式 parentSessionId，所以不会给（可能已退出的）会话登记 leader。
#[test]
fn retry_carries_a_bare_parent_session_as_attribution_only() {
    let mut binding = failed_binding();
    let envelope = &mut binding.metadata.as_mut().unwrap()["dispatchEnvelope"];
    envelope["parentBindingId"] = serde_json::Value::Null;
    envelope["parentSessionId"] = json!("caller-pty");
    let retry = retry_params(&binding).unwrap();
    assert!(retry.parent_binding_id.is_none());
    assert!(retry.parent_session_id.is_none(), "不当显式父会话");
    let inherited = retry.inherited_attribution.expect("归属");
    assert_eq!(inherited.parent_session_id.as_deref(), Some("caller-pty"));

    // 有父绑定时父会话从绑定解析，不另带。
    let retry = retry_params(&failed_binding()).unwrap();
    assert!(retry
        .inherited_attribution
        .is_none_or(|inherited| inherited.parent_session_id.is_none()));
}

#[test]
fn retry_keeps_an_agent_chat_dispatcher() {
    let mut binding = failed_binding();
    let envelope = &mut binding.metadata.as_mut().unwrap()["dispatchEnvelope"];
    envelope["parentChatId"] = json!("tab-chat");
    envelope["parentTitle"] = json!("主控对话");
    let retry = retry_params(&binding).unwrap();
    let inherited = retry.inherited_attribution.unwrap();
    assert_eq!(inherited.parent_chat_id.as_deref(), Some("tab-chat"));
    assert_eq!(inherited.parent_title.as_deref(), Some("主控对话"));
}

#[test]
fn retry_resume_does_not_turn_into_a_new_prompt_task() {
    let mut binding = failed_binding();
    let envelope = &mut binding.metadata.as_mut().unwrap()["dispatchEnvelope"];
    envelope["mode"] = json!("resume");
    envelope["resumeId"] = json!("conversation");
    let retry = retry_params(&binding).unwrap();
    assert_eq!(retry.resume_id.as_deref(), Some("conversation"));
    assert!(retry.prompt.is_none());
    binding.status = TaskBindingStatus::Running;
    assert!(retry_params(&binding).is_err());
}

#[test]
fn retry_fork_forks_the_same_source_again_with_its_opening_prompt() {
    let mut binding = failed_binding();
    let envelope = &mut binding.metadata.as_mut().unwrap()["dispatchEnvelope"];
    envelope["mode"] = json!("fork");
    envelope["forkSessionId"] = json!("source-conversation");
    let retry = retry_params(&binding).unwrap();
    assert_eq!(
        retry.fork_session_id.as_deref(),
        Some("source-conversation")
    );
    assert_eq!(retry.prompt.as_deref(), Some("original task"));
    assert!(retry.resume_id.is_none());

    // 没带 prompt 的分叉同样可重试：分叉来源本身就是任务身份。
    binding.prompt = None;
    let retry = retry_params(&binding).unwrap();
    assert_eq!(
        retry.fork_session_id.as_deref(),
        Some("source-conversation")
    );
    assert!(retry.prompt.is_none());

    // 记录残缺（有 prompt、mode 仍是 fork、但没有源 ID）：拒绝，不能悄悄变成新任务。
    binding.prompt = Some("original task".into());
    let envelope = &mut binding.metadata.as_mut().unwrap()["dispatchEnvelope"];
    envelope.as_object_mut().unwrap().remove("forkSessionId");
    assert!(retry_params(&binding).is_err());
    binding.metadata.as_mut().unwrap()["dispatchEnvelope"]["forkSessionId"] = json!("--last");
    assert!(retry_params(&binding).is_err());
}

#[test]
fn deleted_or_reassigned_workspace_never_falls_back_to_another_environment() {
    let dir = tempfile::tempdir().unwrap();
    let service = WorkspaceService::new(dir.path().join("workspaces"));
    service.create_workspace("other", None).unwrap();
    service.add_project("other", "/repo").unwrap();
    let launch = retry_params(&failed_binding()).unwrap();
    assert!(validate_retry_workspace(&launch, &service).is_err());
    service.create_workspace("workspace", None).unwrap();
    service
        .add_project("workspace", "/different-project")
        .unwrap();
    assert!(validate_retry_workspace(&launch, &service).is_err());
    service.add_project("workspace", "/repo").unwrap();
    assert!(validate_retry_workspace(&launch, &service).is_ok());
}

#[test]
fn duplicate_retry_is_blocked_until_previous_attempt_finishes() {
    let gate = RetryGate::default();
    let claim = gate.enter("task").unwrap();
    assert!(gate.enter("task").is_err());
    assert!(gate.enter("different-task").is_ok());
    drop(claim);
    assert!(gate.enter("task").is_ok());
}
