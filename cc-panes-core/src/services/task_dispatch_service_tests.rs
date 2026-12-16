use super::*;
use crate::models::TaskDispatchOrigin;
use cc_cli_adapters::SkillDeliveryMode;

fn request(cli_tool: Option<&str>) -> TaskDispatchRequest {
    TaskDispatchRequest {
        cli_tool: cli_tool.map(str::to_string),
        project_path: "C:/repo".to_string(),
        prompt: Some("implement the task".to_string()),
        ..Default::default()
    }
}

#[test]
fn dispatch_cwd_and_permission_overrides_validate_and_survive_round_trip() {
    let mut input = request(Some("claude"));
    input.cwd = Some("D:/worktree".into());
    input.permission_mode = Some("default".into());
    input.model_id = Some("model-override".into());
    input.provider_id = Some("provider-override".into());
    input.provider_account_id = Some(" work ".into());
    input.provider_selection = Some("explicit".into());
    let envelope = TaskDispatchService::default().plan(input).unwrap().envelope;
    assert_eq!(envelope.cwd.as_deref(), Some("D:/worktree"));
    assert_eq!(envelope.permission_mode.as_deref(), Some("default"));
    assert_eq!(envelope.model_id.as_deref(), Some("model-override"));
    assert_eq!(envelope.provider_id.as_deref(), Some("provider-override"));
    assert_eq!(envelope.provider_account_id.as_deref(), Some("work"));
    assert_eq!(envelope.provider_selection.as_deref(), Some("explicit"));
    let json = serde_json::to_value(&envelope).unwrap();
    assert_eq!(json["cwd"], "D:/worktree");
    assert_eq!(
        serde_json::from_value::<TaskDispatchEnvelope>(json).unwrap(),
        envelope
    );
    assert_eq!(
        resolve_dispatch_cwd("C:/project", None).unwrap(),
        "C:/project"
    );
    assert_eq!(
        resolve_dispatch_cwd("C:/project", Some("/home/user/repo")).unwrap(),
        "/home/user/repo"
    );
    for invalid in ["", " ", "relative/path", "D:relative", "x\n/y", "x\0/y"] {
        assert!(resolve_dispatch_cwd("C:/project", Some(invalid)).is_err());
    }
    assert_eq!(dispatch_permission_yolo_mode(None).unwrap(), None);
    assert_eq!(
        dispatch_permission_yolo_mode(Some("default")).unwrap(),
        Some(false)
    );
    assert_eq!(
        dispatch_permission_yolo_mode(Some("bypassPermissions")).unwrap(),
        Some(true)
    );
    assert!(dispatch_permission_yolo_mode(Some("invalid")).is_err());
    assert!(dispatch_permission_yolo_mode(Some("")).is_err());
}

#[test]
fn omitted_cwd_leaves_remote_project_identity_for_runtime_resolution() {
    let mut input = request(Some("claude"));
    input.project_path = "ssh://user@host/home/user/repo".into();
    input.runtime_kind = Some("ssh".into());
    let envelope = TaskDispatchService::default().plan(input).unwrap().envelope;
    assert!(envelope.cwd.is_none());
    assert_eq!(envelope.project_path, "ssh://user@host/home/user/repo");
}

#[test]
fn old_dispatch_envelopes_deserialize_without_overrides() {
    let envelope = TaskDispatchService::default()
        .plan(request(Some("claude")))
        .unwrap()
        .envelope;
    let mut json = serde_json::to_value(&envelope).unwrap();
    let object = json.as_object_mut().unwrap();
    for key in ["cwd", "permissionMode", "modelId"] {
        object.remove(key);
    }
    let old: TaskDispatchEnvelope = serde_json::from_value(json).unwrap();
    assert!(old.cwd.is_none());
    assert!(old.permission_mode.is_none());
    assert!(old.model_id.is_none());
}

#[test]
fn defaults_to_claude_and_records_delivery_capabilities() {
    let plan = TaskDispatchService::default().plan(request(None)).unwrap();

    assert_eq!(plan.cli_tool, CliTool::Claude);
    assert_eq!(plan.envelope.resolved_cli_tool, "claude");
    assert_eq!(plan.envelope.mode, TaskDispatchMode::Prompt);
    assert!(plan.envelope.mcp.can_control_orchestration);
    assert_eq!(
        plan.envelope.skill_delivery_modes,
        vec![
            SkillDeliveryMode::NativeCommand,
            SkillDeliveryMode::NativeSkill,
            SkillDeliveryMode::SessionPrompt,
        ]
    );
}

#[test]
fn every_builtin_cli_is_dispatchable_without_a_fixed_whitelist() {
    let service = TaskDispatchService::default();

    for cli_tool in [
        "claude", "codex", "gemini", "kimi", "opencode", "cursor", "grok", "pi",
    ] {
        let plan = service.plan(request(Some(cli_tool))).unwrap();
        assert_eq!(plan.envelope.resolved_cli_tool, cli_tool);
    }
}

#[test]
fn project_file_mcp_target_reports_results_without_skill_delivery() {
    // docs/110 批 2：gemini 经项目 `.gemini/settings.json` 拿到 ccpanes MCP，能回报结果；
    // 它仍没有任何技能投递方式（无挂载参数、无提示词通道）。
    let plan = TaskDispatchService::default()
        .plan(request(Some("gemini")))
        .unwrap();

    assert_eq!(plan.cli_tool, CliTool::Gemini);
    assert!(plan.envelope.mcp.supported);
    assert!(plan.envelope.mcp.can_report_result);
    assert!(plan.envelope.skill_delivery_modes.is_empty());
}

#[test]
fn opencode_reports_durable_results_separately_from_hook_lifecycle_events() {
    let plan = TaskDispatchService::default()
        .plan(request(Some("opencode")))
        .unwrap();

    assert!(plan.envelope.mcp.supported);
    assert!(plan.envelope.mcp.can_control_orchestration);
    assert!(plan.envelope.mcp.can_report_result);
}

#[test]
fn cursor_is_dispatchable_with_mcp_after_user_config_injection() {
    let plan = TaskDispatchService::default()
        .plan(request(Some("cursor")))
        .unwrap();
    assert_eq!(plan.cli_tool, CliTool::Cursor);
    assert!(plan.envelope.mcp.supported);
    assert!(plan.envelope.mcp.can_report_result);
}

#[test]
fn envelope_keeps_parent_and_resume_relationships() {
    let plan = TaskDispatchService::default()
        .plan(TaskDispatchRequest {
            cli_tool: Some("codex".to_string()),
            project_path: "C:/repo".to_string(),
            workspace_name: Some("workspace-a".to_string()),
            profile_id: Some("profile-a".to_string()),
            runtime_kind: Some("wsl".to_string()),
            prompt: None,
            resume_id: Some("resume-a".to_string()),
            parent_binding_id: Some("binding-a".to_string()),
            parent_session_id: Some("session-a".to_string()),
            ..Default::default()
        })
        .unwrap();

    assert_eq!(plan.envelope.mode, TaskDispatchMode::Resume);
    assert_eq!(plan.envelope.resume_id.as_deref(), Some("resume-a"));
    assert_eq!(
        plan.envelope.parent_binding_id.as_deref(),
        Some("binding-a")
    );
    assert_eq!(
        plan.envelope.parent_session_id.as_deref(),
        Some("session-a")
    );
}

#[test]
fn envelope_records_parent_tab_id_and_omits_it_when_unknown() {
    let mut with_tab = request(Some("codex"));
    with_tab.parent_session_id = Some("pty-old".to_string());
    with_tab.parent_tab_id = Some("  tab-master  ".to_string());
    let plan = TaskDispatchService::default().plan(with_tab).unwrap();
    assert_eq!(plan.envelope.parent_tab_id.as_deref(), Some("tab-master"));
    let json = serde_json::to_value(&plan.envelope).unwrap();
    assert_eq!(json["parentTabId"], "tab-master");

    let mut blank = request(Some("codex"));
    blank.parent_tab_id = Some("   ".to_string());
    let plan = TaskDispatchService::default().plan(blank).unwrap();
    assert!(plan.envelope.parent_tab_id.is_none());
    let json = serde_json::to_value(&plan.envelope).unwrap();
    assert!(json.get("parentTabId").is_none());
}

#[test]
fn old_envelopes_without_parent_tab_id_still_deserialize() {
    let envelope: TaskDispatchEnvelope = serde_json::from_value(serde_json::json!({
        "version": 1, "taskId": "t", "bindingId": "b", "mode": "prompt",
        "resolvedCliTool": "claude", "projectPath": "/repo",
        "parentSessionId": "pty-old",
        "mcp": {"supported": true, "canControlOrchestration": true, "canReportResult": true}
    }))
    .unwrap();
    assert_eq!(envelope.parent_session_id.as_deref(), Some("pty-old"));
    assert!(envelope.parent_tab_id.is_none());
}

#[test]
fn origin_and_chat_parent_round_trip_and_unknown_origin_is_tolerated() {
    let mut plan = TaskDispatchService::default()
        .plan(request(Some("codex")))
        .unwrap();
    assert!(!plan.envelope.has_parent());
    plan.envelope.origin = Some(TaskDispatchOrigin::AgentChat);
    plan.envelope.parent_chat_id = Some("tab-chat".to_string());
    plan.envelope.parent_title = Some("主控".to_string());
    assert!(plan.envelope.has_parent());
    let json = serde_json::to_value(&plan.envelope).unwrap();
    assert_eq!(json["origin"], "agentChat");
    assert_eq!(json["parentChatId"], "tab-chat");
    assert_eq!(json["parentTitle"], "主控");
    assert!(json.get("restoredFromBindingId").is_none());

    let mut newer = json.clone();
    newer["origin"] = serde_json::json!("somethingNew");
    let envelope: TaskDispatchEnvelope = serde_json::from_value(newer).unwrap();
    assert_eq!(envelope.origin, Some(TaskDispatchOrigin::Unknown));
}

#[test]
fn rejects_ambiguous_or_unknown_dispatches() {
    let service = TaskDispatchService::default();
    let mut both = request(Some("codex"));
    both.resume_id = Some("resume-a".to_string());
    assert!(service
        .plan(both)
        .unwrap_err()
        .contains("mutually exclusive"));

    assert!(service
        .plan(request(Some("not-a-cli")))
        .unwrap_err()
        .contains("Unknown cliTool"));
}

#[test]
fn fork_dispatch_keeps_the_source_and_allows_an_opening_prompt() {
    let service = TaskDispatchService::default();
    let mut with_prompt = request(Some("claude"));
    with_prompt.fork_session_id = Some("  source-a  ".to_string());
    let plan = service.plan(with_prompt).unwrap();
    assert_eq!(plan.envelope.mode, TaskDispatchMode::Fork);
    assert_eq!(plan.envelope.fork_session_id.as_deref(), Some("source-a"));
    assert_eq!(plan.envelope.resume_id, None);

    let mut bare = request(Some("codex"));
    bare.prompt = None;
    bare.fork_session_id = Some("source-b".to_string());
    let plan = service.plan(bare).unwrap();
    assert_eq!(plan.envelope.mode, TaskDispatchMode::Fork);

    let json = serde_json::to_value(&plan.envelope).unwrap();
    assert_eq!(json["mode"], "fork");
    assert_eq!(json["forkSessionId"], "source-b");
}

#[test]
fn fork_dispatch_rejects_conflicts_and_unsupported_targets() {
    let service = TaskDispatchService::default();
    let fork = |cli: &str| {
        let mut req = request(Some(cli));
        req.fork_session_id = Some("source-a".to_string());
        req
    };

    let mut both = fork("claude");
    both.prompt = None;
    both.resume_id = Some("resume-a".to_string());
    assert!(service
        .plan(both)
        .unwrap_err()
        .contains("mutually exclusive"));

    assert!(service
        .plan(fork("gemini"))
        .unwrap_err()
        .contains("does not support fork"));

    let mut ssh = fork("claude");
    ssh.runtime_kind = Some("ssh".to_string());
    assert!(service.plan(ssh).unwrap_err().contains("SSH"));

    for bad in ["", "   ", "--last"] {
        let mut req = fork("claude");
        req.fork_session_id = Some(bad.to_string());
        assert!(
            service.plan(req).unwrap_err().contains("forkSessionId"),
            "{bad:?}"
        );
    }
}

#[test]
fn envelopes_without_a_fork_source_still_deserialize() {
    let plan = TaskDispatchService::default().plan(request(None)).unwrap();
    let mut json = serde_json::to_value(&plan.envelope).unwrap();
    assert!(json.get("forkSessionId").is_none());
    json["mode"] = serde_json::json!("prompt");
    let restored: TaskDispatchEnvelope = serde_json::from_value(json).unwrap();
    assert_eq!(restored.fork_session_id, None);
}

#[test]
fn rejects_resume_for_a_cli_without_resume_capability() {
    let error = TaskDispatchService::default()
        .plan(TaskDispatchRequest {
            cli_tool: Some("gemini".to_string()),
            project_path: "C:/repo".to_string(),
            prompt: None,
            resume_id: Some("resume-a".to_string()),
            ..Default::default()
        })
        .unwrap_err();

    assert!(error.contains("does not support resume dispatch"));
}

#[test]
fn rejects_blank_prompt_and_resume_id() {
    let service = TaskDispatchService::default();

    let mut blank_prompt = request(Some("codex"));
    blank_prompt.prompt = Some("  \n\t".to_string());
    assert!(service
        .plan(blank_prompt)
        .unwrap_err()
        .contains("prompt cannot be empty"));

    let mut blank_resume = request(Some("codex"));
    blank_resume.prompt = None;
    blank_resume.resume_id = Some("  ".to_string());
    assert!(service
        .plan(blank_resume)
        .unwrap_err()
        .contains("resumeId cannot be empty"));
}

#[test]
fn normalizes_cli_tool_and_resume_id_for_the_envelope() {
    let plan = TaskDispatchService::default()
        .plan(TaskDispatchRequest {
            cli_tool: Some("  CoDeX ".to_string()),
            project_path: "C:/repo".to_string(),
            prompt: None,
            resume_id: Some("  resume-a  ".to_string()),
            ..Default::default()
        })
        .unwrap();

    assert_eq!(plan.cli_tool, CliTool::Codex);
    assert_eq!(plan.envelope.resolved_cli_tool, "codex");
    assert_eq!(plan.envelope.resume_id.as_deref(), Some("resume-a"));
}
