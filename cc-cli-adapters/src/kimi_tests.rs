use super::*;
use serde_json::json;
use tempfile::tempdir;

fn context_with_options(
    data_dir: std::path::PathBuf,
    adapter_options: HashMap<String, serde_json::Value>,
) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "session-1".to_string(),
        project_path: "C:\\project".to_string(),
        workspace_path: None,
        provider: Some(crate::CliProvider {
            id: "kimi-provider".to_string(),
            name: "Kimi Provider".to_string(),
            provider_type: "kimi".to_string(),
            api_key: Some("test-key".to_string()),
            base_url: None,
            region: None,
            project_id: None,
            aws_profile: None,
            config_dir: None,
            codex_wire_api: None,
            is_default: false,
            disable_telemetry: false,
        }),
        executable_override: None,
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
        data_dir,
        shared_mcp_urls: HashMap::new(),
        shared_mcp_stdio: Default::default(),
        shared_mcp_remote: Default::default(),
        hub_covered_mcp_servers: Vec::new(),
        allowed_mcp_server_ids: Vec::new(),
        disable_unlisted_mcp_servers: false,
        skill_mount_paths: Vec::new(),
        workspace_mcp_servers: Default::default(),
        adapter_options,
    }
}

#[test]
fn yolo_mode_adds_kimi_yolo_flag_before_prompt() {
    let dir = tempdir().unwrap();
    let mut ctx = context_with_options(dir.path().to_path_buf(), HashMap::new());
    ctx.provider = None;
    ctx.executable_override = Some("kimi-test".to_string());
    ctx.initial_prompt = Some("hi".to_string());
    let adapter = KimiAdapter::new();
    assert!(!adapter
        .build_command(&ctx)
        .unwrap()
        .args
        .contains(&"--yolo".to_string()));

    ctx.yolo_mode = true;
    let args = adapter.build_command(&ctx).unwrap().args;
    let yolo = args.iter().position(|arg| arg == "--yolo").expect("--yolo");
    let prompt = args.iter().position(|arg| arg == "hi").expect("prompt");
    assert!(yolo < prompt);
    assert!(adapter.capabilities().supports_yolo);
}

fn env_of(ctx: &CliAdapterContext) -> HashMap<String, String> {
    KimiAdapter::new().build_command(ctx).unwrap().env_inject
}

/// Kimi Code 没有 `--config-file`；托管 Provider 走文档里的 `KIMI_MODEL_*`，不写配置文件、
/// 不注入旧 CLI 的 `KIMI_SHARE_DIR`，也不再传 `--model`。
#[test]
fn managed_provider_uses_kimi_model_env_instead_of_config_file() {
    let dir = tempdir().unwrap();
    let mut ctx = context_with_options(
        dir.path().to_path_buf(),
        HashMap::from([("__ccpanesModelId".to_string(), json!("kimi-for-coding"))]),
    );
    ctx.executable_override = Some("kimi-test".to_string());
    let result = KimiAdapter::new().build_command(&ctx).unwrap();
    assert!(!result.args.iter().any(|arg| arg == "--config-file"));
    assert!(!result.args.iter().any(|arg| arg == "--model"));
    assert_eq!(result.env_inject["KIMI_MODEL_NAME"], "kimi-for-coding");
    assert_eq!(result.env_inject["KIMI_MODEL_API_KEY"], "test-key");
    assert_eq!(result.env_inject["KIMI_MODEL_PROVIDER_TYPE"], "kimi");
    assert_eq!(
        result.env_inject["KIMI_MODEL_BASE_URL"],
        DEFAULT_KIMI_BASE_URL
    );
    assert!(!result.env_inject.contains_key("KIMI_SHARE_DIR"));
    assert!(!result.args.iter().any(|arg| arg.contains("test-key")));
    assert!(!dir.path().join("cli-adapters").join("kimi").exists());
}

#[test]
fn managed_provider_without_model_refuses_to_launch() {
    let dir = tempdir().unwrap();
    let mut ctx = context_with_options(dir.path().to_path_buf(), HashMap::new());
    ctx.executable_override = Some("kimi-test".to_string());
    let error = KimiAdapter::new().build_command(&ctx).err().expect("error");
    assert!(error.to_string().contains("KIMI_MODEL_NAME"));
}

#[test]
fn native_provider_mode_injects_no_provider_env_and_keeps_model_flag() {
    let dir = tempdir().unwrap();
    let mut ctx = context_with_options(
        dir.path().to_path_buf(),
        HashMap::from([("__ccpanesModelId".to_string(), json!("my-alias"))]),
    );
    ctx.provider = None;
    ctx.executable_override = Some("kimi-test".to_string());
    let result = KimiAdapter::new().build_command(&ctx).unwrap();
    assert!(!env_of(&ctx)
        .keys()
        .any(|key| key.starts_with("KIMI_MODEL_")));
    let model = result
        .args
        .iter()
        .position(|arg| arg == "--model")
        .expect("--model");
    assert_eq!(result.args[model + 1], "my-alias");
}
