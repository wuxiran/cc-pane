use super::*;
use std::collections::HashMap;

fn context(yolo_mode: bool) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "session-1".to_string(),
        project_path: "/repo".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: Some("gemini-test".to_string()),
        issued_session_id: None,
        yolo_mode,
        launch_id: None,
        resume_id: None,
        skip_mcp: false,
        skip_ccpanes_mcp: false,
        append_system_prompt: None,
        initial_prompt: Some("hi".to_string()),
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
fn yolo_mode_uses_approval_mode_flag_before_prompt() {
    let adapter = GeminiAdapter::new();
    let plain = adapter.build_command(&context(false)).unwrap().args;
    assert!(!plain.iter().any(|arg| arg.starts_with("--approval-mode")));

    let args = adapter.build_command(&context(true)).unwrap().args;
    let yolo = args
        .iter()
        .position(|arg| arg == "--approval-mode=yolo")
        .expect("approval flag");
    let prompt = args.iter().position(|arg| arg == "hi").expect("prompt");
    assert!(yolo < prompt);
    // `--yolo` 与 `--approval-mode` 互斥，绝不能同时出现
    assert!(!args.iter().any(|arg| arg == "--yolo" || arg == "-y"));
    assert!(adapter.capabilities().supports_yolo);
}

/// docs/110 批 3：隔离 = `--allowed-mcp-server-names`（排在 prompt 前）；空白名单用哨兵名。
#[test]
fn isolation_passes_allowlist_before_prompt() {
    let adapter = GeminiAdapter::new();
    let plain = adapter.build_command(&context(false)).unwrap().args;
    assert!(!plain.iter().any(|arg| arg == "--allowed-mcp-server-names"));

    let mut ctx = context(false);
    ctx.disable_unlisted_mcp_servers = true;
    let args = adapter.build_command(&ctx).unwrap().args;
    let flag = args
        .iter()
        .position(|arg| arg == "--allowed-mcp-server-names")
        .expect("allowlist flag");
    assert_eq!(args[flag + 1], NO_SERVER_SENTINEL);
    assert_eq!(args.last().map(String::as_str), Some("hi"));

    ctx.allowed_mcp_server_ids = vec!["zeta".to_string(), "alpha".to_string()];
    let names = allowed_server_names(&ctx, &["ccpanes".to_string(), "alpha".to_string()]);
    assert_eq!(names, "alpha,ccpanes,zeta");
}
