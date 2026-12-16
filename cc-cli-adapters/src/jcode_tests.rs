use super::*;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};

fn context(provider: Option<crate::CliProvider>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "session-1".to_string(),
        project_path: "C:\\project".to_string(),
        workspace_path: None,
        provider,
        executable_override: Some("jcode-test".to_string()),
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

fn provider(provider_type: &str) -> crate::CliProvider {
    crate::CliProvider {
        id: "managed-provider".to_string(),
        name: "Managed Provider".to_string(),
        provider_type: provider_type.to_string(),
        api_key: Some("managed-secret".to_string()),
        base_url: Some("https://gateway.example.com/anthropic".to_string()),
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
fn native_launch_only_pins_no_update_and_ignores_unsupported_inputs() {
    let mut ctx = context(None);
    ctx.yolo_mode = true;
    ctx.append_system_prompt = Some("Follow the repository instructions".to_string());
    ctx.initial_prompt = Some("Inspect the issue".to_string());

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.command, "jcode-test");
    // TUI 不接受位置参数 prompt / system prompt / yolo，全部静默忽略
    assert_eq!(result.args, vec!["--no-update"]);
    assert!(result.env_inject.is_empty());
    assert!(result.env_remove.is_empty());
}

#[test]
fn managed_anthropic_provider_pins_api_channel_without_leaking_credentials() {
    let mut ctx = context(Some(provider("anthropic")));
    ctx.adapter_options
        .insert("__ccpanesModelId".to_string(), json!("claude-sonnet-4-6"));

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result.args,
        vec![
            "--no-update",
            "--provider",
            "anthropic-api",
            "--model",
            "claude-sonnet-4-6"
        ]
    );
    // 凭证由启动核心的通用 Provider env 注入，适配器不得重复注入，
    // 更不能出现在命令行
    assert!(!result.env_inject.contains_key("ANTHROPIC_API_KEY"));
    assert!(!result.args.iter().any(|arg| arg.contains("managed-secret")));
}

#[test]
fn proxy_provider_also_pins_anthropic_api_channel() {
    let ctx = context(Some(provider("proxy")));

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert!(result
        .args
        .windows(2)
        .any(|pair| pair == ["--provider", "anthropic-api"]));
}

#[test]
fn unrelated_provider_type_does_not_pin_channel() {
    let ctx = context(Some(provider("open_ai")));

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["--no-update"]);
}

#[test]
fn effort_option_maps_to_reasoning_effort_env() {
    let mut ctx = context(None);
    ctx.adapter_options
        .insert("effort".to_string(), json!("xhigh"));

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result
            .env_inject
            .get(JCODE_ANTHROPIC_EFFORT_ENV)
            .map(String::as_str),
        Some("xhigh")
    );
    assert_eq!(
        result
            .env_inject
            .get(JCODE_OPENAI_EFFORT_ENV)
            .map(String::as_str),
        Some("xhigh")
    );
}

#[test]
fn invalid_effort_value_is_dropped() {
    let mut ctx = context(None);
    ctx.adapter_options
        .insert("effort".to_string(), json!("turbo"));

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert!(result.env_inject.is_empty());
}

#[test]
fn resume_id_and_extra_args_pass_through() {
    let mut ctx = context(None);
    ctx.resume_id = Some("session_fox_123_abc".to_string());
    ctx.adapter_options
        .insert("extraArgs".to_string(), json!(["--quiet"]));

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(
        result.args,
        vec!["--no-update", "--resume", "session_fox_123_abc", "--quiet"]
    );
}

#[test]
fn blank_resume_id_is_ignored() {
    let mut ctx = context(None);
    ctx.resume_id = Some("   ".to_string());

    let result = JcodeAdapter::new().build_command(&ctx).unwrap();

    assert_eq!(result.args, vec!["--no-update"]);
}

#[test]
fn capabilities_match_current_integration_surface() {
    let adapter = JcodeAdapter::new();
    let info = adapter.info();
    assert_eq!(info.id, "jcode");
    assert_eq!(info.executable, "jcode");
    assert_eq!(info.version_args, vec!["--version".to_string()]);

    let caps = adapter.capabilities();
    assert!(caps.supports_provider);
    assert!(caps.supports_effort_option);
    assert!(!caps.supports_resume);
    assert!(
        caps.supports_mcp,
        "jcode natively reads .jcode/mcp.json (stdio only, docs/104)"
    );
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
    // ccpanes MCP（ctl 代理 stdio）带 core 工具集，含 report_to_leader 等
    // 持久任务结果通道 → 默认实现跟随 supports_mcp 翻真（docs/104）。
    // jcode 仍不可被编排启动（supports_orchestrated_launch=false），
    // 该能力只在用户手动挂 TaskBinding 时生效。
    assert!(adapter.can_report_task_result());
    assert_eq!(caps.compatible_provider_types, vec!["anthropic", "proxy"]);
}

#[test]
fn skills_land_in_jcode_home_with_native_skill_mode() {
    let adapter = JcodeAdapter::new();
    assert_eq!(
        adapter.global_skills_dir(),
        dirs::home_dir().map(|home| home.join(".jcode").join("skills"))
    );
    assert_eq!(
        adapter.skill_delivery_modes(),
        vec![crate::SkillDeliveryMode::NativeSkill]
    );
    assert!(adapter.global_commands_dir().is_none());
}

fn mcp_context(dir: &std::path::Path) -> CliAdapterContext {
    let mut ctx = context(None);
    ctx.project_path = dir.to_string_lossy().into_owned();
    ctx
}

#[test]
fn mcp_sync_writes_stdio_entries_and_skips_http() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = mcp_context(dir.path());
    ctx.workspace_mcp_servers = BTreeMap::from([
        (
            "stdio-one".to_string(),
            json!({"command":"npx","args":["-y","srv"],"env":{}}),
        ),
        (
            "http-one".to_string(),
            json!({"type":"http","url":"https://remote/mcp"}),
        ),
    ]);
    ctx.shared_mcp_urls = HashMap::from([
        (
            "shared-stdio".to_string(),
            "http://127.0.0.1:3101/mcp".to_string(),
        ),
        (
            "shared-http-only".to_string(),
            "http://127.0.0.1:3102/mcp".to_string(),
        ),
    ]);
    ctx.shared_mcp_stdio = BTreeMap::from([(
        "shared-stdio".to_string(),
        json!({"command":"node","args":["server.js"],"env":{}}),
    )]);
    ctx.orchestrator_port = Some(3100);
    ctx.orchestrator_token = Some("tok".to_string());
    ctx.adapter_options
        .insert("mcpProxyEnabled".to_string(), json!(true));
    ctx.adapter_options.insert(
        "mcpProxyCommand".to_string(),
        json!(dir.path().join("cc-panes-ctl.exe").to_string_lossy()),
    );

    JcodeAdapter::new().build_command(&ctx).unwrap();

    let target = dir.path().join(".jcode").join("mcp.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    let servers = value["mcpServers"].as_object().unwrap();
    // stdio 层条目保留；http 层条目照写（v0.96+ 支持远程 MCP，docs/MCP_REMOTE.md）
    assert_eq!(servers["stdio-one"]["command"], "npx");
    assert_eq!(servers["http-one"]["type"], "http");
    // 共享 MCP 优先原始 stdio 定义；没有 stdio 源的走 HTTP 桥
    assert_eq!(servers["shared-stdio"]["command"], "node");
    assert_eq!(
        servers["shared-http-only"]["url"],
        "http://127.0.0.1:3102/mcp"
    );
    // ccpanes 走 ctl mcp-proxy 的 stdio 包装，参数里没有 launchId / 数据目录（来自环境变量）
    assert_eq!(servers["ccpanes"]["args"], json!(["mcp-proxy"]));
    // token 守卫
    let guard = std::fs::read_to_string(dir.path().join(".jcode").join(".gitignore")).unwrap();
    assert!(guard.contains("mcp.json"));
}

#[test]
fn mcp_sync_without_proxy_falls_back_to_http_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = mcp_context(dir.path());
    ctx.orchestrator_port = Some(3100);
    ctx.orchestrator_token = Some("tok".to_string());
    ctx.workspace_mcp_servers =
        BTreeMap::from([("stdio-one".to_string(), json!({"command":"npx"}))]);

    JcodeAdapter::new().build_command(&ctx).unwrap();

    let target = dir.path().join(".jcode").join("mcp.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(value["mcpServers"]["stdio-one"]["command"], "npx");
    // 没有 ctl 代理时退回 HTTP（只有 v0.96+ 认），token 是占位符不落盘
    let ccpanes = &value["mcpServers"]["ccpanes"];
    assert_eq!(ccpanes["type"], "http");
    assert_eq!(
        ccpanes["headers"]["Authorization"],
        "Bearer ${CC_PANES_API_TOKEN}"
    );
}

#[test]
fn skip_mcp_clears_previously_injected_entries() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = mcp_context(dir.path());
    ctx.workspace_mcp_servers =
        BTreeMap::from([("stdio-one".to_string(), json!({"command":"npx"}))]);
    JcodeAdapter::new().build_command(&ctx).unwrap();

    ctx.skip_mcp = true;
    JcodeAdapter::new().build_command(&ctx).unwrap();

    let target = dir.path().join(".jcode").join("mcp.json");
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
    assert!(
        value["mcpServers"].as_object().unwrap().is_empty(),
        "jcode reads the file live: stale entries would keep injecting"
    );
}
