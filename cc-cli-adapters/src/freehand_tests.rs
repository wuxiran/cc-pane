use super::*;
use serde_json::json;

fn context(provider: Option<CliProvider>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "session-1".to_string(),
        project_path: "/project".to_string(),
        workspace_path: None,
        provider,
        executable_override: Some("freehand-test".to_string()),
        adapter_options: HashMap::new(),
        resume_id: None,
        issued_session_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        yolo_mode: false,
        append_system_prompt: None,
        initial_prompt: None,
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

fn provider(provider_type: &str, base_url: Option<&str>) -> CliProvider {
    CliProvider {
        id: "managed-provider".to_string(),
        name: "Managed Provider".to_string(),
        provider_type: provider_type.to_string(),
        api_key: Some("managed-secret".to_string()),
        base_url: base_url.map(str::to_string),
        ..Default::default()
    }
}

fn build(ctx: &CliAdapterContext) -> CliCommandResult {
    FreehandAdapter::new().build_command(ctx).unwrap()
}

#[test]
fn native_launch_is_bare_and_ignores_unsupported_inputs() {
    let mut ctx = context(None);
    ctx.yolo_mode = true;
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());

    let result = build(&ctx);

    assert_eq!(result.command, "freehand-test");
    assert!(result.args.is_empty());
    assert!(result.env_inject.is_empty());
    assert!(result.env_remove.is_empty());
}

#[test]
fn initial_prompt_is_the_last_positional_argument() {
    let mut ctx = context(None);
    ctx.initial_prompt = Some("  fix the failing test ".to_string());
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("gpt-5.5"));
    ctx.adapter_options
        .insert("extraArgs".to_string(), json!(["--fork"]));

    let result = build(&ctx);

    assert_eq!(
        result.args,
        vec!["--model", "gpt-5.5", "--fork", "fix the failing test"]
    );
}

#[test]
fn prompt_that_looks_like_an_option_or_subcommand_gets_a_leading_space() {
    assert_eq!(
        freehand_prompt_arg("--help me").as_deref(),
        Some(" --help me")
    );
    assert_eq!(freehand_prompt_arg("update").as_deref(), Some(" update"));
    assert_eq!(
        freehand_prompt_arg("update the docs").as_deref(),
        Some("update the docs")
    );
    assert_eq!(freehand_prompt_arg("   "), None);
}

#[test]
fn managed_anthropic_provider_pins_provider_and_api_base_without_leaking_key() {
    let mut ctx = context(Some(provider(
        "anthropic",
        Some("https://gateway.example.com/anthropic"),
    )));
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("claude-sonnet-4-6"));

    let result = build(&ctx);

    assert_eq!(
        result.args,
        vec![
            "--provider",
            "anthropic",
            "--api-base",
            "https://gateway.example.com/anthropic",
            "--model",
            "claude-sonnet-4-6"
        ]
    );
    // ANTHROPIC_API_KEY 由启动核心的通用 Provider env 注入，适配器不重复、不进命令行
    assert!(result.env_inject.is_empty());
    assert!(!result.args.iter().any(|arg| arg.contains("managed-secret")));
}

#[test]
fn proxy_provider_without_base_url_only_pins_anthropic() {
    let result = build(&context(Some(provider("proxy", None))));
    assert_eq!(result.args, vec!["--provider", "anthropic"]);
}

#[test]
fn openai_provider_uses_responses_and_points_key_env_at_codex_api_key() {
    let result = build(&context(Some(provider(
        "open_ai",
        Some("https://relay.example.com/v1"),
    ))));

    assert_eq!(
        result.args,
        vec![
            "--provider",
            "openai-responses",
            "--api-base",
            "https://relay.example.com/v1",
            "--api-key-env",
            "CODEX_API_KEY"
        ]
    );
    assert!(!result.args.iter().any(|arg| arg.contains("managed-secret")));
}

#[test]
fn openai_chat_wire_requires_model_and_base() {
    let mut chat = provider("open_ai", Some("https://openrouter.ai/api/v1"));
    chat.codex_wire_api = Some("chat".to_string());
    let mut ctx = context(Some(chat));

    let error = FreehandAdapter::new()
        .build_command(&ctx)
        .err()
        .expect("chat wire without a model must fail");
    assert!(error.to_string().contains("model"), "{error}");

    ctx.adapter_options.insert(
        "__ccpanesModelId".to_string(),
        json!("anthropic/claude-opus-5.5"),
    );
    let result = build(&ctx);
    assert_eq!(
        result.args,
        vec![
            "--provider",
            "openai-chat",
            "--api-base",
            "https://openrouter.ai/api/v1",
            "--api-key-env",
            "CODEX_API_KEY",
            "--model",
            "anthropic/claude-opus-5.5"
        ]
    );
}

#[test]
fn openai_login_account_leaves_freehand_own_sign_in() {
    let mut login = provider("open_ai", None);
    login.api_key = None;
    let result = build(&context(Some(login)));
    assert!(result.args.is_empty());
}

#[test]
fn unsupported_provider_type_is_rejected() {
    let error = FreehandAdapter::new()
        .build_command(&context(Some(provider("gemini", None))))
        .err()
        .expect("gemini provider must be rejected");
    assert!(error.to_string().contains("not supported by Freehand"));
}

#[test]
fn resume_skips_provider_flags_but_keeps_model_and_effort() {
    let mut ctx = context(Some(provider("anthropic", Some("https://gw.example.com"))));
    ctx.resume_id = Some(" 20261206-101500-abc123 ".to_string());
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("claude-opus-5-5"));
    ctx.adapter_options
        .insert("effort".to_string(), json!("XHigh"));

    let result = build(&ctx);

    assert_eq!(
        result.args,
        vec![
            "--resume",
            "20261206-101500-abc123",
            "--model",
            "claude-opus-5-5",
            "--effort",
            "xhigh"
        ]
    );
}

#[test]
fn blank_resume_and_invalid_effort_are_ignored() {
    let mut ctx = context(None);
    ctx.resume_id = Some("   ".to_string());
    ctx.adapter_options
        .insert("effort".to_string(), json!("turbo"));
    assert!(build(&ctx).args.is_empty());
}

#[test]
fn capabilities_match_current_integration_surface() {
    let adapter = FreehandAdapter::new();
    let info = adapter.info();
    assert_eq!(info.id, "freehand");
    assert_eq!(info.executable, "freehand");
    assert_eq!(info.version_args, vec!["--version".to_string()]);

    let caps = adapter.capabilities();
    assert!(caps.supports_provider);
    assert!(caps.supports_resume);
    assert!(caps.supports_effort_option);
    assert!(!caps.supports_mcp);
    assert!(!caps.supports_system_prompt);
    assert!(!caps.supports_workspace);
    assert!(!caps.supports_project_hooks);
    assert!(!caps.supports_issued_session_id);
    assert!(!caps.supports_rpc);
    assert!(!caps.supports_structured_result);
    assert!(!caps.supports_yolo);
    assert!(!caps.supports_orchestrated_launch);
    assert!(!caps.supports_verbose_option);
    assert!(!caps.supports_max_turns_option);
    assert!(!adapter.can_report_task_result());
    assert_eq!(
        caps.compatible_provider_types,
        vec!["anthropic", "proxy", "open_ai"]
    );

    let profile = adapter.injection_profile();
    assert!(!profile.mcp.any());
    assert_eq!(profile.skills.mount, crate::SkillMount::ProjectFile);
    assert!(profile.runtimes.wsl.launch);
    assert!(!profile.runtimes.ssh.launch);
}

#[test]
fn skills_are_linked_into_the_launch_dir_freehand_skills() {
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let mount = tempfile::tempdir().unwrap();
    let skill = mount.path().join("skills").join("demo-skill");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: demo\n---\nbody\n",
    )
    .unwrap();

    let mut ctx = context(None);
    ctx.session_id = "freehand-skill-session".to_string();
    ctx.data_dir = data.path().to_path_buf();
    ctx.project_path = project.path().to_string_lossy().into_owned();
    ctx.skill_mount_paths = vec![mount.path().to_string_lossy().into_owned()];

    build(&ctx);

    let linked = project
        .path()
        .join(".freehand")
        .join("skills")
        .join("demo-skill")
        .join("SKILL.md");
    assert!(
        linked.is_file(),
        "skill should be linked into .freehand/skills"
    );
    assert!(!project.path().join(".agents").exists());

    crate::project_skills::release_session(data.path(), &ctx.session_id);
    assert!(!linked.exists(), "release removes our link");
}

#[test]
fn global_skills_dir_follows_freehand_home() {
    let adapter = FreehandAdapter::new();
    let dir = adapter.global_skills_dir().unwrap();
    assert!(dir.ends_with("skills"));
    assert_eq!(
        adapter.skill_delivery_modes(),
        vec![crate::SkillDeliveryMode::NativeSkill]
    );
}
