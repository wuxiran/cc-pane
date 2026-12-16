use super::*;
use serde_json::json;

fn context() -> CliAdapterContext {
    CliAdapterContext {
        session_id: "session-1".to_string(),
        project_path: "/project".to_string(),
        workspace_path: Some("/workspace".to_string()),
        provider: None,
        executable_override: Some("kiro-cli-test".to_string()),
        issued_session_id: None,
        yolo_mode: false,
        launch_id: None,
        resume_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        append_system_prompt: None,
        initial_prompt: None,
        orchestrator_port: None,
        orchestrator_token: None,
        data_dir: std::env::temp_dir(),
        shared_mcp_urls: HashMap::new(),
        shared_mcp_stdio: Default::default(),
        shared_mcp_remote: Default::default(),
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
        disable_unlisted_mcp_servers: false,
        skill_mount_paths: Vec::new(),
        workspace_mcp_servers: Default::default(),
        adapter_options: HashMap::new(),
    }
}

#[test]
fn bare_launch_ignores_unsupported_inputs() {
    let mut ctx = context();
    ctx.yolo_mode = true;
    ctx.resume_id = Some("previous-session".to_string());
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
    ctx.adapter_options
        .insert("effort".to_string(), json!("high"));

    let result = KiroAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.command, "kiro-cli-test");
    assert!(result.args.is_empty(), "unexpected args: {:?}", result.args);
    assert!(result.env_inject.is_empty());
    assert!(result.env_remove.is_empty());
}

#[test]
fn initial_prompt_uses_documented_entry() {
    let mut ctx = context();
    ctx.initial_prompt = Some("  Inspect the issue  ".to_string());

    let result = KiroAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["chat", "Inspect the issue"]);

    ctx.initial_prompt = Some("   ".to_string());
    let blank = KiroAdapter::new().build_command(&ctx).unwrap();
    assert!(blank.args.is_empty());
}

#[test]
fn extra_args_pass_through() {
    let mut ctx = context();
    ctx.adapter_options
        .insert("extraArgs".to_string(), json!(["--foo", " ", "bar"]));

    let result = KiroAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["--foo", "bar"]);
}

#[test]
fn capabilities_are_conservative() {
    let adapter = KiroAdapter::new();
    let info = adapter.info();
    assert_eq!(info.id, "kiro");
    assert_eq!(info.executable, "kiro-cli");

    let caps = adapter.capabilities();
    assert!(!caps.supports_provider);
    assert!(!caps.supports_resume);
    assert!(!caps.supports_mcp);
    assert!(!caps.supports_system_prompt);
    assert!(!caps.supports_workspace);
    assert!(!caps.supports_project_hooks);
    assert!(!caps.supports_issued_session_id);
    assert!(!caps.supports_rpc);
    assert!(!caps.supports_structured_result);
    assert!(!caps.supports_yolo);
    assert!(!caps.supports_orchestrated_launch);
    assert!(!caps.supports_effort_option);
    assert!(!caps.supports_verbose_option);
    assert!(!caps.supports_max_turns_option);
    assert!(caps.compatible_provider_types.is_empty());
    assert!(!adapter.can_report_task_result());
    let profile = adapter.injection_profile();
    assert!(profile.runtimes.wsl.launch);
    assert!(!profile.runtimes.ssh.launch);
    assert!(!profile.mcp.shared);
    assert!(adapter.skill_delivery_modes().is_empty());
}
