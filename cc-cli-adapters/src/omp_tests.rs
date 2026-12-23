use super::*;
use crate::pi::{
    cleanup_omp_managed_state, pi_managed_state_key, PiAdapterOptions, PI_CODING_AGENT_DIR_ENV,
    PI_CODING_AGENT_SESSION_DIR_ENV, PI_MANAGED_STATE_DIR_NAME, PI_NATIVE_PROVIDER_OPTION,
    PI_SESSION_NAME_OPTION, PI_TRANSPORT_OPTION,
};
use crate::CliProvider;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

fn context(managed_provider: Option<CliProvider>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "pane-session".to_string(),
        project_path: "/repo".to_string(),
        workspace_path: None,
        provider: managed_provider,
        executable_override: Some("omp-test".to_string()),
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

fn provider(provider_type: &str) -> CliProvider {
    CliProvider {
        id: "managed-provider".to_string(),
        name: "Managed Provider".to_string(),
        provider_type: provider_type.to_string(),
        api_key: Some("managed-secret".to_string()),
        base_url: None,
        region: None,
        project_id: None,
        aws_profile: None,
        config_dir: None,
        codex_wire_api: None,
        is_default: false,
        disable_telemetry: false,
    }
}

#[test]
fn yolo_mode_forces_omp_yolo_approval() {
    let mut ctx = context(None);
    let result = OmpAdapter::new().build_command(&ctx).unwrap();
    assert!(!result.args.iter().any(|arg| arg == "--yolo"));
    ctx.yolo_mode = true;
    let result = OmpAdapter::new().build_command(&ctx).unwrap();
    assert!(result.args.iter().any(|arg| arg == "--yolo"));
}

#[test]
fn native_command_omits_pi_only_flags_and_ignores_stale_pi_options() {
    let mut ctx = context(None);
    // Launch profiles shared across tools can carry leftover Pi keys; omp
    // must not consume or reject them.
    ctx.adapter_options = HashMap::from([
        (PI_TRANSPORT_OPTION.to_string(), json!("rpc")),
        (PI_NATIVE_PROVIDER_OPTION.to_string(), json!("openai-codex")),
        (PI_SESSION_NAME_OPTION.to_string(), json!("Research")),
        ("effort".to_string(), json!("xhigh")),
        ("extraArgs".to_string(), json!(["--flag"])),
    ]);
    ctx.resume_id = Some("omp-session-id".to_string());
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
    ctx.initial_prompt = Some("Inspect the issue".to_string());

    let result = OmpAdapter::new().build_command(&ctx).unwrap();
    assert_eq!(result.command, "omp-test");
    assert_eq!(
        result.args,
        vec![
            "--thinking",
            "xhigh",
            "--append-system-prompt",
            "Follow the repository instructions",
            "--session",
            "omp-session-id",
            "--flag",
            "Inspect the issue",
        ]
    );
    assert!(result.env_inject.is_empty());
    assert!(result.env_remove.is_empty());
}

#[test]
fn managed_provider_uses_omp_state_dirs_and_environment_credentials() {
    let mut ctx = context(Some(provider("anthropic")));
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("claude-sonnet-4"));
    ctx.initial_prompt = Some("Review this change".to_string());

    let result = OmpAdapter::new().build_command(&ctx).unwrap();
    assert_eq!(
        result.args,
        vec![
            "--provider",
            "anthropic",
            "--model",
            "claude-sonnet-4",
            "Review this change"
        ]
    );
    assert_eq!(
        result
            .env_inject
            .get("ANTHROPIC_API_KEY")
            .map(String::as_str),
        Some("managed-secret")
    );
    let state_dir = result
        .env_inject
        .get(PI_CODING_AGENT_DIR_ENV)
        .expect("managed omp state directory");
    let expected_state_dir = ctx
        .data_dir
        .join("omp-managed")
        .join("runs")
        .join(pi_managed_state_key(&ctx.session_id));
    assert_eq!(PathBuf::from(state_dir), expected_state_dir);
    assert!(PathBuf::from(state_dir).starts_with(ctx.data_dir.join("omp-managed")));
    assert!(result
        .env_inject
        .get(PI_CODING_AGENT_SESSION_DIR_ENV)
        .is_some_and(
            |path| path.ends_with(".omp\\agent\\sessions\\ccpanes-managed")
                || path.ends_with(".omp/agent/sessions/ccpanes-managed")
        ));
    assert!(!result.args.iter().any(|arg| arg.contains("managed-secret")));
}

#[test]
fn omp_state_cleanup_is_isolated_from_pi_state() {
    let data_dir = std::env::temp_dir();
    let session_id = format!("omp-cleanup-{}", std::process::id());
    let omp_dir = data_dir
        .join("omp-managed")
        .join("runs")
        .join(pi_managed_state_key(&session_id));
    let pi_dir = data_dir
        .join(PI_MANAGED_STATE_DIR_NAME)
        .join("runs")
        .join(pi_managed_state_key(&session_id));
    std::fs::create_dir_all(&omp_dir).expect("create omp state dir");
    std::fs::create_dir_all(&pi_dir).expect("create pi state dir");
    std::fs::write(omp_dir.join("state.json"), "test").expect("seed omp state");

    cleanup_omp_managed_state(&data_dir, &session_id).expect("cleanup omp state");

    assert!(!omp_dir.exists());
    assert!(pi_dir.exists(), "omp cleanup must not touch pi state");
    std::fs::remove_dir_all(&pi_dir).ok();
}

#[test]
fn omp_capabilities_match_current_integration_surface() {
    let adapter = OmpAdapter::new();
    let info = adapter.info();
    assert_eq!(info.id, "omp");
    assert_eq!(info.executable, "omp");
    let caps = adapter.capabilities();
    assert!(!caps.supports_rpc);
    assert!(!caps.supports_structured_result);
    assert!(!adapter.can_report_task_result());
    assert!(
        caps.supports_mcp,
        "omp natively reads .omp/mcp.json (docs/104)"
    );
    assert!(caps.supports_yolo);
    assert!(!caps.supports_orchestrated_launch);
    assert!(!caps.supports_effort_option);
    assert!(!caps.supports_verbose_option);
    assert!(!caps.supports_max_turns_option);
    assert_eq!(
        adapter.skill_delivery_modes(),
        vec![SkillDeliveryMode::PiSkill]
    );
    assert_eq!(
        adapter.global_skills_dir(),
        dirs::home_dir().map(|home| home.join(".omp").join("agent").join("skills"))
    );
}

#[test]
fn pi_only_options_do_not_surface_in_omp_errors() {
    // Invalid Pi-specific values must be ignored rather than rejected,
    // because omp never consumes those option keys.
    let mut ctx = context(None);
    ctx.adapter_options
        .insert(PI_TRANSPORT_OPTION.to_string(), json!("invalid-transport"));
    assert!(OmpAdapter::new().build_command(&ctx).is_ok());
    assert!(
        PiAdapterOptions::from_adapter_options(&ctx.adapter_options).is_err(),
        "the same payload must still be invalid for the Pi adapter"
    );
}

#[test]
fn mcp_sync_writes_project_omp_config() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(None);
    ctx.data_dir = dir.path().join("isolated-data");
    ctx.project_path = dir.path().to_string_lossy().into_owned();
    ctx.orchestrator_port = Some(3100);
    ctx.orchestrator_token = Some("tok".to_string());
    ctx.workspace_mcp_servers = BTreeMap::from([
        (
            "layer-stdio".to_string(),
            json!({"command":"npx","args":["-y","ctx7"],"env":{}}),
        ),
        (
            "layer-http".to_string(),
            json!({"type":"http","url":"https://remote/mcp"}),
        ),
    ]);
    ctx.shared_mcp_urls = HashMap::from([(
        "shared1".to_string(),
        "http://127.0.0.1:3101/mcp".to_string(),
    )]);

    ctx.launch_id = Some("launch-omp-1".to_string());
    let result = OmpAdapter::new().build_command(&ctx).unwrap();

    let target = dir.path().join(".omp").join("mcp.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    // 层条目 stdio + http 原样进（omp 全支持）
    assert_eq!(value["mcpServers"]["layer-stdio"]["command"], "npx");
    assert_eq!(
        value["mcpServers"]["layer-http"]["url"],
        "https://remote/mcp"
    );
    // 共享 MCP 走 HTTP 桥 URL
    assert_eq!(value["mcpServers"]["shared1"]["type"], "http");
    // ccpanes 内置（docs/110 批 2）：HTTP + Authorization，端口 / token / launchId 全是
    // `${VAR}` 占位符，文件里没有秘密；真实值走本会话环境变量
    assert_eq!(
        value["mcpServers"]["ccpanes"]["url"],
        "http://127.0.0.1:${CC_PANES_API_PORT}/mcp?launchId=${CC_PANES_LAUNCH_ID}"
    );
    assert_eq!(
        value["mcpServers"]["ccpanes"]["headers"]["Authorization"],
        "Bearer ${CC_PANES_API_TOKEN}"
    );
    assert!(!std::fs::read_to_string(&target).unwrap().contains("tok\""));
    assert_eq!(result.env_inject["CC_PANES_API_TOKEN"], "tok");
    assert_eq!(result.env_inject["CC_PANES_API_PORT"], "3100");
    assert_eq!(result.env_inject["CC_PANES_LAUNCH_ID"], "launch-omp-1");
    // token 守卫：.omp/.gitignore 覆盖 mcp.json
    let guard = std::fs::read_to_string(dir.path().join(".omp").join(".gitignore")).unwrap();
    assert!(guard.contains("mcp.json"));
}

#[test]
fn skip_mcp_removes_previously_injected_entries() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(None);
    ctx.data_dir = dir.path().join("isolated-data");
    ctx.project_path = dir.path().to_string_lossy().into_owned();
    ctx.workspace_mcp_servers = BTreeMap::from([("ctx7".to_string(), json!({"command":"npx"}))]);
    OmpAdapter::new().build_command(&ctx).unwrap();
    let receipt = crate::mcp_file_injection::receipt_path(dir.path(), "omp");
    assert!(
        crate::mcp_file_injection::read_receipt(&receipt).contains("ctx7"),
        "first sync must record ownership before testing cleanup"
    );
    assert!(dir.path().join(".omp").join("mcp.json").exists());

    ctx.skip_mcp = true;
    OmpAdapter::new().build_command(&ctx).unwrap();

    let target = dir.path().join(".omp").join("mcp.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(
        value["mcpServers"].as_object().unwrap().len(),
        0,
        "skip_mcp must clear managed entries (omp reads the file live)"
    );
}

#[test]
fn user_owned_entry_with_same_name_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let tool_dir = dir.path().join(".omp");
    std::fs::create_dir_all(&tool_dir).unwrap();
    std::fs::write(
        tool_dir.join("mcp.json"),
        json!({"mcpServers":{"ctx7":{"command":"user-own"}}}).to_string(),
    )
    .unwrap();
    let mut ctx = context(None);
    ctx.data_dir = dir.path().join("isolated-data");
    ctx.project_path = dir.path().to_string_lossy().into_owned();
    ctx.workspace_mcp_servers =
        BTreeMap::from([("ctx7".to_string(), json!({"command":"ccpanes-version"}))]);

    OmpAdapter::new().build_command(&ctx).unwrap();

    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(tool_dir.join("mcp.json")).unwrap()).unwrap();
    assert_eq!(value["mcpServers"]["ctx7"]["command"], "user-own");
}

#[test]
fn managed_custom_base_url_is_still_rejected_for_omp() {
    let mut custom = provider("open_ai");
    custom.base_url = Some("https://gateway.example/v1".to_string());
    let error = match OmpAdapter::new().build_command(&context(Some(custom))) {
        Ok(_) => panic!("omp has no verified relay config; a custom endpoint must be rejected"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("custom endpoints"));
}
