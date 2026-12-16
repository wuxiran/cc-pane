use super::*;
use tempfile::tempdir;

pub(crate) fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: "/tmp/project".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: executable_override.map(str::to_string),
        adapter_options: Default::default(),
        resume_id: Some("thread-123".to_string()),
        issued_session_id: None,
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
fn build_command_uses_executable_override() {
    let adapter = CodexAdapter::new();
    let ctx = test_context(Some("/opt/codex-next/bin/codex"));

    let result = adapter.build_command(&ctx).unwrap();

    assert_eq!(result.command, "/opt/codex-next/bin/codex");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "resume" && pair[1] == "thread-123"));
    assert_eq!(result.args.last().map(String::as_str), Some("hello"));
}

#[test]
fn build_command_injects_model_before_resume_subcommand() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), serde_json::json!("gpt-5.4"));

    let result = adapter.build_command(&ctx).unwrap();

    let model_pos = result
        .args
        .windows(2)
        .position(|pair| pair[0] == "--model" && pair[1] == "gpt-5.4")
        .expect("model argument present");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(model_pos < resume_pos);
}

#[test]
fn build_command_injects_native_config_leaves_before_resume_subcommand() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options.insert(
        crate::NATIVE_CODEX_CONFIG_OPTION.to_string(),
        serde_json::json!([
            "service_tier=\"fast\"",
            "model_context_window=400000",
            "not-a-pair"
        ]),
    );

    let result = adapter.build_command(&ctx).unwrap();

    let tier_pos = result
        .args
        .windows(2)
        .position(|pair| pair[0] == "-c" && pair[1] == "service_tier=\"fast\"")
        .expect("native config leaf present");
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "-c" && pair[1] == "model_context_window=400000"));
    assert!(!result.args.iter().any(|arg| arg == "not-a-pair"));
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(tier_pos < resume_pos);
}

pub(crate) fn login_account_context(account_dir: &Path) -> CliAdapterContext {
    let mut ctx = test_context(Some("codex-test"));
    ctx.provider = Some(crate::CliProvider {
        id: "openai".to_string(),
        name: "OpenAI".to_string(),
        provider_type: "open_ai".to_string(),
        config_dir: Some(account_dir.to_string_lossy().into_owned()),
        ..Default::default()
    });
    ctx
}

/// 会话用了登录账号：Codex 主目录以账号目录为准，不看 CC-Panes 进程自己的环境。
#[test]
fn login_account_session_resolves_codex_home_to_the_account_dir() {
    let account = tempdir().unwrap();
    let ctx = login_account_context(account.path());

    assert_eq!(
        CodexAdapter::codex_home(&ctx),
        Some(account.path().to_path_buf())
    );
    // 没有登录账号时退回进程环境 / ~/.codex。
    assert_eq!(
        CodexAdapter::codex_home(&test_context(None)),
        CodexAdapter::real_codex_home()
    );
}

/// 只有一个 `CODEX_HOME`：适配器自己不往子进程环境里写它（账号目录由供应商解析层
/// 作为环境变量注入），也不把它塞进命令行参数。
#[test]
fn login_account_session_never_injects_a_second_codex_home() {
    let account = tempdir().unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.skip_mcp = false;
    ctx.skill_mount_paths = vec![account.path().join("skill").to_string_lossy().into_owned()];

    let result = CodexAdapter::new().build_command(&ctx).unwrap();

    assert!(!result.env_inject.contains_key("CODEX_HOME"));
    assert!(!result.env_remove.iter().any(|key| key == "CODEX_HOME"));
    assert!(!result.args.iter().any(|arg| arg.contains("CODEX_HOME")));
}

#[test]
fn build_command_injects_reasoning_effort_before_resume() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("high"));

    let result = adapter.build_command(&ctx).unwrap();

    let effort_pos = result
        .args
        .iter()
        .position(|arg| arg == "model_reasoning_effort=high")
        .expect("effort override present");
    assert_eq!(result.args[effort_pos - 1], "-c");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(effort_pos < resume_pos, "-c must precede resume subcommand");
}

#[test]
fn build_command_maps_max_effort_to_xhigh() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("effort".to_string(), serde_json::json!("max"));

    let result = adapter.build_command(&ctx).unwrap();

    assert!(result
        .args
        .iter()
        .any(|arg| arg == "model_reasoning_effort=xhigh"));
    assert!(!result
        .args
        .iter()
        .any(|arg| arg.contains("model_reasoning_effort=max")));
}

#[test]
fn build_command_places_extra_args_before_resume_subcommand() {
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex-next/bin/codex"));
    ctx.adapter_options
        .insert("extraArgs".to_string(), serde_json::json!(["--foo", "bar"]));

    let result = adapter.build_command(&ctx).unwrap();

    let foo_pos = result
        .args
        .iter()
        .position(|arg| arg == "--foo")
        .expect("extra arg present");
    assert_eq!(result.args[foo_pos + 1], "bar");
    let resume_pos = result
        .args
        .iter()
        .position(|arg| arg == "resume")
        .expect("resume subcommand present");
    assert!(foo_pos < resume_pos, "extraArgs must precede resume");
    assert_eq!(result.args.last().map(String::as_str), Some("hello"));
}

// ============ cc-pane 抽象事件映射测试 ============

#[test]
fn map_cc_pane_event_covers_only_verified_events() {
    let a = CodexAdapter::new();
    // 支持的事件
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionInit).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionResume).is_some());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolAfter(ToolMatcher::any()))
        .is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::PromptBefore).is_some());
    assert!(a.map_cc_pane_event(&CcPaneEvent::TurnEnd).is_some());

    // 不支持的事件应返回 None
    assert!(a.map_cc_pane_event(&CcPaneEvent::SessionEnd).is_none());
    assert!(a
        .map_cc_pane_event(&CcPaneEvent::ToolBefore(ToolMatcher::any()))
        .is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::BeforeCompact).is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::WaitingInput).is_none());
    assert!(a.map_cc_pane_event(&CcPaneEvent::Error).is_none());
}

#[test]
fn unsupported_cc_pane_event_reason_nonempty_for_unsupported() {
    let a = CodexAdapter::new();
    // 支持的事件 reason 应为 None
    assert!(a
        .unsupported_cc_pane_event_reason(&CcPaneEvent::SessionInit)
        .is_none());
    // 不支持的事件 reason 应非空
    let reason = a.unsupported_cc_pane_event_reason(&CcPaneEvent::SessionEnd);
    assert!(reason.is_some() && !reason.unwrap().is_empty());
}

#[test]
fn build_command_creates_native_fork_without_resuming_parent() {
    let mut ctx = test_context(Some("fixture-cli"));
    ctx.resume_id = None;
    ctx.adapter_options
        .insert("forkSessionId".into(), serde_json::json!("parent-id"));
    let result = CodexAdapter::new().build_command(&ctx).unwrap();
    assert!(result.args.windows(2).any(|p| p == ["fork", "parent-id"]));
    assert!(!result.args.iter().any(|p| p == "resume"));
}

/// 恢复会话不能被启动更新菜单挡住；新会话照常提示更新。
#[test]
fn resume_skips_the_startup_update_menu() {
    const SKIP: &str = "check_for_update_on_startup=false";
    let adapter = CodexAdapter::new();
    let mut ctx = test_context(Some("/opt/codex"));
    let args = |ctx: &CliAdapterContext| {
        let input = LaunchArgsInput::local(ctx);
        adapter.launch_args(&input).unwrap().args
    };

    let resumed = args(&ctx);
    let at = resumed.iter().position(|arg| arg == SKIP).unwrap();
    assert_eq!(resumed[at - 1], "-c");
    assert!(at < resumed.iter().position(|arg| arg == "resume").unwrap());

    ctx.resume_id = None;
    assert!(!args(&ctx).iter().any(|arg| arg == SKIP));
}
