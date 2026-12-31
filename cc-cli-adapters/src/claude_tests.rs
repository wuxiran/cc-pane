use super::*;

/// 内置 skill 以插件目录形式按会话挂载，不复制任何东西到 ~/.claude/skills。
#[test]
fn build_command_mounts_skills_as_plugin_dirs() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/test-bin/claude"));
    ctx.skill_mount_paths = vec![
        "/ccpanes/builtin".to_string(),
        "  ".to_string(),
        "/ccpanes/extra".to_string(),
    ];

    let result = adapter.build_command(&ctx).expect("build command");
    let mounts: Vec<&String> = result
        .args
        .iter()
        .enumerate()
        .filter(|(index, _)| *index > 0 && result.args[index - 1] == "--plugin-dir")
        .map(|(_, value)| value)
        .collect();

    assert_eq!(
        mounts,
        vec!["/ccpanes/builtin", "/ccpanes/extra"],
        "blank entries must be skipped"
    );
}

/// docs/110 批 3：隔离时传 `--strict-mcp-config`（MCP 全关、没有 `--mcp-config` 时也传），
/// 不隔离时不传。
#[test]
fn strict_mcp_config_follows_isolation() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some("/test-bin/claude"));
    let strict = |ctx: &CliAdapterContext| {
        adapter
            .build_command(ctx)
            .unwrap()
            .args
            .iter()
            .any(|arg| arg == "--strict-mcp-config")
    };
    assert!(!strict(&ctx));
    ctx.disable_unlisted_mcp_servers = true;
    assert!(strict(&ctx), "skip_mcp + isolation still means strict");
    let args = adapter.build_command(&ctx).unwrap().args;
    let flag = args.iter().position(|arg| arg == "--strict-mcp-config");
    let prompt = args.iter().position(|arg| arg == "hello");
    assert!(flag < prompt, "flag must come before the prompt");
}

#[test]
fn build_command_without_skill_mounts_emits_no_plugin_dir() {
    let adapter = ClaudeAdapter::new();
    let ctx = test_context(Some("/test-bin/claude"));
    let result = adapter.build_command(&ctx).expect("build command");
    assert!(!result.args.iter().any(|arg| arg == "--plugin-dir"));
}

pub(crate) fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: "/tmp/project".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: executable_override.map(str::to_string),
        adapter_options: Default::default(),
        resume_id: None,
        issued_session_id: Some("issued-session".to_string()),
        skip_mcp: true,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: None,
        initial_prompt: Some("hello".to_string()),
        orchestrator_port: None,
        orchestrator_token: None,
        launch_id: None,
        data_dir: std::env::temp_dir(),
        shared_mcp_urls: HashMap::new(),
        shared_mcp_stdio: Default::default(),
        shared_mcp_remote: Default::default(),
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
        disable_unlisted_mcp_servers: false,
        skill_mount_paths: Vec::new(),
        workspace_mcp_servers: Default::default(),
    }
}

#[test]
fn build_command_uses_executable_override_without_resolving_claude() {
    let adapter = ClaudeAdapter::new();
    let ctx = test_context(Some(r"C:\Tools\claude-wrapper.exe"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(result.command, r"C:\Tools\claude-wrapper.exe");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--session-id" && pair[1] == "issued-session"));
    assert_eq!(
        &result.args[result.args.len() - 2..],
        ["--".to_string(), "hello".to_string()]
    );
}

#[test]
fn build_command_injects_model_before_session_and_prompt() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.resume_id = Some("session-123".to_string());
    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        serde_json::json!("claude-sonnet-4-6"),
    );

    let result = adapter.build_command(&ctx).unwrap();

    let model_pos = result
        .args
        .windows(2)
        .position(|pair| pair[0] == "--model" && pair[1] == "claude-sonnet-4-6")
        .expect("model argument present");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "--resume")
        .expect("resume argument present");
    let prompt_pos = result
        .args
        .iter()
        .position(|arg| arg == "--")
        .expect("prompt separator present");
    assert!(model_pos < resume_pos);
    assert!(resume_pos < prompt_pos);
}

#[test]
fn build_command_omits_model_when_no_model_was_resolved() {
    let adapter = ClaudeAdapter::new();
    let ctx = test_context(Some(r"C:\Tools\claude.exe"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(!result.args.iter().any(|arg| arg == "--model"));
}

#[test]
fn build_command_injects_max_thinking_tokens_for_effort() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("low"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(
        result
            .env_inject
            .get("MAX_THINKING_TOKENS")
            .map(String::as_str),
        Some("4096")
    );

    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("max"));
    let result = adapter.build_command(&ctx).unwrap();
    assert_eq!(
        result
            .env_inject
            .get("MAX_THINKING_TOKENS")
            .map(String::as_str),
        Some("63999")
    );
}

#[test]
fn build_command_skips_thinking_tokens_without_valid_effort() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));

    let result = adapter.build_command(&ctx).unwrap();
    assert!(result.env_inject.is_empty());

    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("default"));
    let result = adapter.build_command(&ctx).unwrap();
    assert!(result.env_inject.is_empty());
}

#[test]
fn build_command_places_extra_args_before_prompt_separator() {
    let adapter = ClaudeAdapter::new();
    let mut ctx = test_context(Some(r"C:\Tools\claude.exe"));
    ctx.adapter_options
        .insert("extraArgs".to_string(), serde_json::json!(["--foo"]));
    ctx.adapter_options
        .insert("verbose".to_string(), serde_json::json!(true));
    ctx.adapter_options
        .insert("maxTurns".to_string(), serde_json::json!(12));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result.args.iter().any(|arg| arg == "--verbose"));
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--max-turns" && pair[1] == "12"));
    let foo_pos = result
        .args
        .iter()
        .position(|arg| arg == "--foo")
        .expect("extra arg present");
    let sep_pos = result
        .args
        .iter()
        .position(|arg| arg == "--")
        .expect("prompt separator present");
    assert!(foo_pos < sep_pos, "extraArgs must precede `--` separator");
    assert_eq!(
        &result.args[result.args.len() - 2..],
        ["--".to_string(), "hello".to_string()]
    );
}

#[test]
fn yolo_mode_arg_uses_claude_skip_permissions_flag() {
    let mut args = Vec::new();

    ClaudeAdapter::push_yolo_mode_arg(&mut args);

    assert_eq!(args, vec!["--dangerously-skip-permissions".to_string()]);
}

// ============ cc-pane 抽象事件映射测试 ============

#[test]
fn map_cc_pane_event_covers_all_10_events() {
    let a = ClaudeAdapter::new();
    // 10 个 cc-pane 事件，Claude 应当全部支持（≈100% 继承）
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionInit).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionResume).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionEnd).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::PromptBefore).is_some());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolBefore(ToolMatcher::any()))
        .is_some());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher::any()))
        .is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::TurnEnd).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::WaitingInput).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_some());
}

#[test]
fn map_cc_pane_event_matchers_match_expectations() {
    let a = ClaudeAdapter::new();
    let b = a.map_cc_pane_event(&CcPaneEvent::SessionResume).unwrap();
    assert_eq!(b.event, "SessionStart");
    assert_eq!(b.matcher.as_deref(), Some("resume|compact|clear"));

    let b = a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).unwrap();
    assert_eq!(b.event, "PreCompact");
    assert_eq!(b.matcher.as_deref(), Some("manual|auto"));

    let b = a.map_cc_pane_event(&CcPaneEvent::WaitingInput).unwrap();
    assert_eq!(b.event, "Notification");
    // WaitingInput 只收「agent 真被挡住」的两类；下面三类是历史误收，锁死不许回来：
    // idle_prompt = 人走开（非 agent 阻塞），elicitation_complete/response = 已答完（语义相反）
    let matcher = b.matcher.as_deref().unwrap();
    assert_eq!(matcher, "permission_prompt|elicitation_dialog");
    for noisy in [
        "idle_prompt",
        "elicitation_complete",
        "elicitation_response",
    ] {
        assert!(
            !matcher.contains(noisy),
            "误报源 {noisy} 不得重新混入 WaitingInput"
        );
    }
    // HOOK_DEFS 与 map_cc_pane_event 必须同口径，否则装出去的 hook 与运行期判定打架
    let hook_def = HOOK_DEFS
        .iter()
        .find(|def| def.name == "state-waiting-input")
        .expect("state-waiting-input hook def");
    assert_eq!(hook_def.matcher, matcher);
}

#[test]
fn render_cc_pane_tool_matcher_translates_tool_kinds() {
    let a = ClaudeAdapter::new();
    assert_eq!(a.render_cc_pane_tool_matcher(&ToolMatcher::any()), None);
    let m = ToolMatcher {
        tool: ToolKind::Bash,
        path_glob: None,
        bash_cmd_prefix: Some("rm -rf".into()),
    };
    assert_eq!(a.render_cc_pane_tool_matcher(&m).as_deref(), Some("Bash"));
    let m = ToolMatcher {
        tool: ToolKind::Write,
        path_glob: Some(".claude/**".into()),
        bash_cmd_prefix: None,
    };
    assert_eq!(a.render_cc_pane_tool_matcher(&m).as_deref(), Some("Write"));
}
#[test]
fn build_command_creates_native_fork_without_resuming_parent() {
    let mut ctx = test_context(Some("fixture-cli"));
    ctx.resume_id = None;
    ctx.adapter_options
        .insert("forkSessionId".into(), serde_json::json!("parent-id"));
    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    assert!(result
        .args
        .windows(2)
        .any(|p| p == ["--resume", "parent-id"]));
    assert!(result.args.iter().any(|p| p == "--fork-session"));
}

#[test]
fn decode_hook_tells_compaction_phases_apart() {
    use crate::CompactPhase::*;
    let phase = |payload: serde_json::Value| ClaudeAdapter::new().decode_hook(&payload).compact;
    let hook = |event: &str, key: &str, value: &str| {
        phase(serde_json::json!({ "hook_event_name": event, key: value }))
    };
    assert_eq!(hook("PreCompact", "trigger", "manual"), Some(ManualStart));
    assert_eq!(hook("PreCompact", "trigger", "auto"), Some(AutoStart));
    assert_eq!(hook("SessionStart", "source", "compact"), Some(Finished));
    assert_eq!(hook("SessionStart", "source", "resume"), None);
}
