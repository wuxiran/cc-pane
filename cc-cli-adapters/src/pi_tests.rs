use super::*;
use serde_json::json;

fn context(managed_provider: Option<CliProvider>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "pane-session".to_string(),
        project_path: "/repo".to_string(),
        workspace_path: None,
        provider: managed_provider,
        executable_override: Some("pi-test".to_string()),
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
fn typed_options_parse_defaults_and_reject_invalid_values() {
    assert_eq!(
        PiAdapterOptions::from_adapter_options(&HashMap::new()).unwrap(),
        PiAdapterOptions::default()
    );
    let invalid = HashMap::from([(
        PI_TRANSPORT_OPTION.to_string(),
        Value::String("background".to_string()),
    )]);
    assert!(PiAdapterOptions::from_adapter_options(&invalid).is_err());
    let invalid = HashMap::from([(
        PI_PROJECT_TRUST_OPTION.to_string(),
        Value::String("yes".to_string()),
    )]);
    assert!(PiAdapterOptions::from_adapter_options(&invalid).is_err());
}

#[test]
fn native_command_uses_pi_options_without_touching_native_auth() {
    let mut ctx = context(None);
    ctx.adapter_options = HashMap::from([
        (PI_TRANSPORT_OPTION.to_string(), json!("rpc")),
        (PI_NATIVE_PROVIDER_OPTION.to_string(), json!("openai-codex")),
        (PI_NATIVE_MODEL_OPTION.to_string(), json!("gpt-5")),
        (PI_PROJECT_TRUST_OPTION.to_string(), json!("deny")),
        (PI_SESSION_NAME_OPTION.to_string(), json!("Research")),
        ("effort".to_string(), json!("high")),
    ]);
    ctx.resume_id = Some("pi-session-id".to_string());
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
    ctx.initial_prompt = Some("Inspect the issue".to_string());

    let result = PiAdapter::new().build_command(&ctx).unwrap();
    assert_eq!(result.command, "pi-test");
    assert_eq!(
        result.args,
        vec![
            "--mode",
            "rpc",
            "--provider",
            "openai-codex",
            "--model",
            "gpt-5",
            "--thinking",
            "high",
            "--append-system-prompt",
            "Follow the repository instructions",
            "--session",
            "pi-session-id",
            "--name",
            "Research",
            "--no-approve",
            "Inspect the issue",
        ]
    );
    assert!(result.env_inject.is_empty());
    // 无 MCP 注入时只留下休眠守卫：摘除环境里可能残留的桥配置路径
    assert_eq!(result.env_remove, vec![CCPANES_MCP_CONFIG_ENV.to_string()]);
}

#[test]
fn managed_openai_uses_environment_never_api_key_argument() {
    let mut ctx = context(Some(provider("open_ai")));
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("gpt-5"));
    ctx.initial_prompt = Some("Review this change".to_string());

    let result = PiAdapter::new().build_command(&ctx).unwrap();
    assert_eq!(
        result.args,
        vec![
            "--provider",
            "openai",
            "--model",
            "gpt-5",
            "Review this change"
        ]
    );
    assert_eq!(
        result.env_inject.get("OPENAI_API_KEY").map(String::as_str),
        Some("managed-secret")
    );
    let state_dir = result
        .env_inject
        .get(PI_CODING_AGENT_DIR_ENV)
        .expect("managed Pi state directory");
    assert_eq!(
        PathBuf::from(state_dir),
        pi_managed_state_dir(&ctx.data_dir, &ctx.session_id)
    );
    assert_ne!(
        PathBuf::from(state_dir),
        dirs::home_dir()
            .expect("home directory")
            .join(".pi")
            .join("agent")
    );
    assert_eq!(
        result
            .env_inject
            .get(PI_CODING_AGENT_SESSION_DIR_ENV)
            .map(PathBuf::from),
        pi_managed_sessions_dir()
    );
    assert!(result
        .env_remove
        .iter()
        .any(|key| key == PI_CODING_AGENT_DIR_ENV));
    assert!(result
        .env_remove
        .iter()
        .any(|key| key == PI_CODING_AGENT_SESSION_DIR_ENV));
    assert!(!result.args.iter().any(|arg| arg.contains("managed-secret")));
    assert!(!result.args.iter().any(|arg| arg == "--api-key"));
}

#[test]
fn managed_launches_use_distinct_state_dirs_but_share_a_stable_session_root() {
    let mut first_context = context(Some(provider("open_ai")));
    first_context.session_id = "managed-first".to_string();
    let mut second_context = first_context.clone();
    second_context.session_id = "managed-second".to_string();

    let first = PiAdapter::new().build_command(&first_context).unwrap();
    let second = PiAdapter::new().build_command(&second_context).unwrap();

    assert_ne!(
        first.env_inject.get(PI_CODING_AGENT_DIR_ENV),
        second.env_inject.get(PI_CODING_AGENT_DIR_ENV)
    );
    assert_eq!(
        first.env_inject.get(PI_CODING_AGENT_SESSION_DIR_ENV),
        second.env_inject.get(PI_CODING_AGENT_SESSION_DIR_ENV)
    );
    assert!(first
        .env_inject
        .get(PI_CODING_AGENT_SESSION_DIR_ENV)
        .is_some_and(
            |path| path.ends_with(".pi\\agent\\sessions\\ccpanes-managed")
                || path.ends_with(".pi/agent/sessions/ccpanes-managed")
        ));
}

#[test]
fn managed_provider_rejects_unmapped_type() {
    let error = match PiAdapter::new().build_command(&context(Some(provider("proxy")))) {
        Ok(_) => panic!("an unmapped provider must be rejected"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("not mapped"));
}

#[test]
fn managed_custom_base_url_routes_the_builtin_provider_through_models_json() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(Some({
        let mut custom = provider("anthropic");
        custom.base_url = Some("https://relay.example/".to_string());
        custom
    }));
    ctx.data_dir = dir.path().to_path_buf();
    let result = PiAdapter::new().build_command(&ctx).unwrap();
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair == ["--provider", "anthropic"]));
    let agent_dir = PathBuf::from(&result.env_inject[PI_CODING_AGENT_DIR_ENV]);
    let models: Value =
        serde_json::from_str(&std::fs::read_to_string(agent_dir.join("models.json")).unwrap())
            .unwrap();
    assert_eq!(
        models,
        json!({ "providers": { "anthropic": { "baseUrl": "https://relay.example" } } })
    );
    // 密钥只在进程环境里，不落进 models.json
    assert!(result.env_inject.contains_key("ANTHROPIC_API_KEY"));
    assert!(!models.to_string().contains("key"));
}

#[test]
fn managed_official_base_url_writes_no_models_json() {
    let dir = tempfile::tempdir().unwrap();
    let mut official = provider("open_ai");
    official.base_url = Some("https://api.openai.com/v1/".to_string());
    assert_eq!(pi_managed_custom_base_url(&official), None);
    let mut ctx = context(Some(official));
    ctx.data_dir = dir.path().to_path_buf();
    let result = PiAdapter::new().build_command(&ctx).unwrap();
    let agent_dir = PathBuf::from(&result.env_inject[PI_CODING_AGENT_DIR_ENV]);
    assert!(!agent_dir.join("models.json").exists());
}

#[test]
fn yolo_mode_never_implies_project_trust() {
    let mut ctx = context(None);
    ctx.yolo_mode = true;
    let result = PiAdapter::new().build_command(&ctx).unwrap();
    assert!(!result.args.iter().any(|arg| arg == "--approve"));
    assert!(!result.args.iter().any(|arg| arg == "--no-approve"));
    // Pi 没有权限确认可跳过：YOLO 不产生任何 flag（omp 才有 --yolo）
    assert!(!result.args.iter().any(|arg| arg == "--yolo"));

    ctx.adapter_options
        .insert(PI_PROJECT_TRUST_OPTION.to_string(), json!("approve"));
    let result = PiAdapter::new().build_command(&ctx).unwrap();
    assert!(result.args.iter().any(|arg| arg == "--approve"));
}

#[test]
fn extra_args_cannot_supply_api_keys() {
    let mut ctx = context(None);
    ctx.adapter_options
        .insert("extraArgs".to_string(), json!(["--api-key", "not-allowed"]));
    let error = match PiAdapter::new().build_command(&ctx) {
        Ok(_) => panic!("extraArgs must not accept an API key"),
        Err(error) => error,
    };
    assert!(error.to_string().contains("process environment"));
}

#[test]
fn managed_extra_args_cannot_override_ccpanes_session_storage() {
    for extra_arg in ["--session-dir", "--session-dir=custom", "--no-session"] {
        let mut ctx = context(Some(provider("open_ai")));
        ctx.adapter_options
            .insert("extraArgs".to_string(), json!([extra_arg]));

        let error = match PiAdapter::new().build_command(&ctx) {
            Ok(_) => panic!("managed Pi must retain its session storage"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("CC-Panes storage"));
    }

    let mut native = context(None);
    native
        .adapter_options
        .insert("extraArgs".to_string(), json!(["--session-dir=custom"]));
    assert!(PiAdapter::new().build_command(&native).is_ok());
}

#[test]
fn pi_capabilities_match_actual_integration_surface() {
    let adapter = PiAdapter::new();
    let caps = adapter.capabilities();
    assert!(caps.supports_rpc);
    assert!(caps.supports_structured_result);
    assert!(
        caps.supports_mcp,
        "pi gets MCP through the CC-Panes extension bridge (docs/104)"
    );
    assert!(!caps.supports_project_hooks);
    assert!(!caps.supports_issued_session_id);
    assert!(!caps.supports_yolo);
    assert!(caps.supports_orchestrated_launch);
    assert!(!caps.supports_effort_option);
    assert!(!caps.supports_verbose_option);
    assert!(!caps.supports_max_turns_option);
    assert_eq!(
        adapter.skill_delivery_modes(),
        vec![SkillDeliveryMode::PiSkill]
    );
}

fn mcp_context(dir: &Path, managed_provider: Option<CliProvider>) -> CliAdapterContext {
    let mut ctx = context(managed_provider);
    ctx.session_id = "mcp-bridge-session".to_string();
    ctx.data_dir = dir.to_path_buf();
    ctx.orchestrator_port = Some(3100);
    ctx.orchestrator_token = Some("tok".to_string());
    ctx
}

#[test]
fn managed_launch_writes_bridge_config_and_extension_into_isolated_agent_root() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = mcp_context(dir.path(), Some(provider("anthropic")));
    ctx.workspace_mcp_servers = std::collections::BTreeMap::from([(
        "ctx7".to_string(),
        json!({"command":"npx","args":["-y","ctx7"],"env":{}}),
    )]);

    let result = PiAdapter::new().build_command(&ctx).unwrap();

    // env：CCPANES_MCP_CONFIG 指向 per-session 配置
    let config_env = result
        .env_inject
        .get(CCPANES_MCP_CONFIG_ENV)
        .expect("bridge config env");
    let config_path = PathBuf::from(config_env);
    assert_eq!(
        config_path,
        dir.path().join("mcp-pi-mcp-bridge-session.json")
    );
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    // 层条目 + ccpanes HTTP（带 Authorization，不带 launchId）
    assert_eq!(config["mcpServers"]["ctx7"]["command"], "npx");
    assert_eq!(
        config["mcpServers"]["ccpanes"]["url"],
        "http://127.0.0.1:3100/mcp?token=tok"
    );
    assert_eq!(
        config["mcpServers"]["ccpanes"]["headers"]["Authorization"],
        "Bearer tok"
    );
    // 扩展落进隔离 agent root（PI_CODING_AGENT_DIR/extensions）
    let managed_dir = result
        .env_inject
        .get(PI_CODING_AGENT_DIR_ENV)
        .expect("managed agent dir");
    let extension = PathBuf::from(managed_dir)
        .join("extensions")
        .join("ccpanes-mcp.js");
    let source = std::fs::read_to_string(&extension).expect("extension installed");
    assert!(source.contains("CCPANES_MCP_CONFIG"));
    assert!(source.contains("registerTool"));
}

#[test]
fn skip_mcp_keeps_bridge_inert() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = mcp_context(dir.path(), Some(provider("anthropic")));
    ctx.skip_mcp = true;
    ctx.workspace_mcp_servers =
        std::collections::BTreeMap::from([("ctx7".to_string(), json!({"command":"npx"}))]);

    let result = PiAdapter::new().build_command(&ctx).unwrap();

    assert!(
        !result.env_inject.contains_key(CCPANES_MCP_CONFIG_ENV),
        "skip_mcp must not activate the bridge"
    );
    assert!(result
        .env_remove
        .contains(&CCPANES_MCP_CONFIG_ENV.to_string()));
    assert!(!dir.path().join("mcp-pi-mcp-bridge-session.json").exists());
}

#[test]
fn dormant_without_any_mcp_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = mcp_context(dir.path(), None);
    ctx.orchestrator_port = None;
    ctx.orchestrator_token = None;

    let result = PiAdapter::new().build_command(&ctx).unwrap();

    // 无任何 MCP 源：不写配置、不落扩展（原生启动的扩展落点是真实
    // ~/.pi，测试绝不能触碰；落点解析由 extension_dir_* 单测覆盖）
    assert!(!result.env_inject.contains_key(CCPANES_MCP_CONFIG_ENV));
    assert_eq!(result.env_remove, vec![CCPANES_MCP_CONFIG_ENV.to_string()]);
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "data dir must stay clean when the bridge is dormant"
    );
}

#[test]
fn gc_removes_stale_pi_configs_only() {
    let dir = tempfile::tempdir().unwrap();
    let stale = dir.path().join("mcp-pi-old-session.json");
    std::fs::write(&stale, "{}").unwrap();
    filetime_set_two_hours_ago(&stale);
    let fresh = dir.path().join("mcp-pi-new-session.json");
    std::fs::write(&fresh, "{}").unwrap();
    let unrelated = dir.path().join("other.json");
    std::fs::write(&unrelated, "{}").unwrap();

    gc_stale_pi_mcp_configs(dir.path(), "mcp-pi-current.json");

    assert!(!stale.exists(), "stale pi config must be collected");
    assert!(fresh.exists(), "fresh pi config must survive");
    assert!(unrelated.exists(), "unrelated files must not be touched");
}

/// `std::fs::FileTimes`（Rust 1.75+ 稳定）：跨平台把 mtime 拨回 2 小时前。
fn filetime_set_two_hours_ago(path: &Path) {
    use std::fs::FileTimes;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open for time travel");
    let mtime = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    file.set_times(FileTimes::new().set_modified(mtime))
        .expect("set mtime");
}

#[test]
fn extension_dir_prefers_managed_agent_root_over_home() {
    let mut env_inject = HashMap::new();
    env_inject.insert(
        PI_CODING_AGENT_DIR_ENV.to_string(),
        "/managed/root".to_string(),
    );
    let managed = pi_extension_dir(&env_inject, Some(PathBuf::from("/home/user")));
    assert_eq!(managed, Some(PathBuf::from("/managed/root/extensions")));

    let native = pi_extension_dir(&HashMap::new(), Some(PathBuf::from("/home/user")));
    assert_eq!(
        native,
        Some(PathBuf::from("/home/user/.pi/agent/extensions"))
    );

    let headless = pi_extension_dir(&HashMap::new(), None);
    assert_eq!(headless, None);
}
