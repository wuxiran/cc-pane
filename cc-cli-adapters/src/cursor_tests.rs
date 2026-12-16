use super::*;
use std::collections::HashMap;

fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: r"D:\work\demo".to_string(),
        workspace_path: None,
        provider: None,
        executable_override: executable_override.map(str::to_string),
        adapter_options: Default::default(),
        resume_id: None,
        issued_session_id: None,
        skip_mcp: true,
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

#[test]
fn capabilities_enable_orchestrated_launch_mcp_and_yolo() {
    let caps = CursorAdapter::new().capabilities().clone();
    assert!(caps.supports_orchestrated_launch);
    assert!(caps.supports_yolo);
    assert!(caps.supports_resume);
    assert!(caps.supports_workspace);
    assert!(caps.supports_mcp);
}

#[test]
fn build_command_always_trusts_and_binds_workspace() {
    let adapter = CursorAdapter::new();
    let ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
    let result = adapter.build_command(&ctx).unwrap();
    assert!(result.args.iter().any(|arg| arg == "--trust"));
    assert!(result.args.iter().any(|arg| arg == "--approve-mcps"));
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--workspace" && pair[1] == r"D:\work\demo"));
    assert!(!result.args.iter().any(|arg| arg == "--force"));
    assert!(!result.args.iter().any(|arg| arg == "--print"));
}

#[test]
fn build_command_yolo_and_print_mode() {
    let adapter = CursorAdapter::new();
    let mut ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
    ctx.yolo_mode = true;
    ctx.adapter_options
        .insert("print".into(), serde_json::json!(true));
    let result = adapter.build_command(&ctx).unwrap();
    assert!(result.args.iter().any(|arg| arg == "--force"));
    assert!(result.args.iter().any(|arg| arg == "--print"));
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--output-format" && pair[1] == "text"));
}

#[test]
fn build_command_readonly_forces_mode_ask_once() {
    let adapter = CursorAdapter::new();
    let mut ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
    ctx.adapter_options
        .insert("readOnly".into(), serde_json::json!(true));
    ctx.adapter_options
        .insert("extraArgs".into(), serde_json::json!(["--mode", "agent"]));
    let result = adapter.build_command(&ctx).unwrap();
    let mode_flags = result
        .args
        .windows(2)
        .filter(|pair| pair[0] == "--mode")
        .collect::<Vec<_>>();
    assert_eq!(mode_flags.len(), 1);
    assert_eq!(mode_flags[0][1], "ask");
    assert!(!result.args.iter().any(|arg| arg == "agent"));
}

#[test]
fn build_command_model_resume_prompt_order() {
    let adapter = CursorAdapter::new();
    let mut ctx = test_context(Some(r"C:\tools\cursor-agent.cmd"));
    ctx.adapter_options.insert(
        "__ccpanesModelId".into(),
        serde_json::Value::String("claude-fable-5-high".into()),
    );
    ctx.resume_id = Some("chat-abc".into());
    ctx.initial_prompt = Some("只回复 cursor-cli-ok，不改文件".into());
    ctx.adapter_options
        .insert("extraArgs".into(), serde_json::json!(["--mode", "ask"]));

    let result = adapter.build_command(&ctx).unwrap();
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--model" && pair[1] == "claude-fable-5-high"));
    assert!(result
        .args
        .windows(2)
        .any(|pair| pair[0] == "--resume" && pair[1] == "chat-abc"));
    assert_eq!(
        result.args.last().map(String::as_str),
        Some("只回复 cursor-cli-ok，不改文件")
    );
}

#[test]
fn legacy_user_entries_are_removed_but_user_servers_survive() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.json");
    fs::write(
        &path,
        r#"{"mcpServers":{
                "ccpanes":{"url":"http://127.0.0.1:9/mcp?token=x&launchId=l1"},
                "shared-a":{"url":"http://127.0.0.1:41000/mcp"},
                "shared-b":{"url":"http://127.0.0.1:41001/mcp","headers":{"A":"b"}},
                "context7":{"url":"https://mcp.context7.com/mcp"}
            }}"#,
    )
    .unwrap();
    let shared = HashMap::from([
        (
            "shared-a".to_string(),
            "http://127.0.0.1:41000/mcp".to_string(),
        ),
        (
            "shared-b".to_string(),
            "http://127.0.0.1:41001/mcp".to_string(),
        ),
    ]);
    // 用户已有的备份不被迁移覆盖；没有时照常写。
    let backup = path.with_extension("json.bak");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(&backup, "mine").unwrap();
    assert!(CursorAdapter::remove_legacy_entries_at(&path, &shared).unwrap());
    assert_eq!(fs::read_to_string(&backup).unwrap(), "mine");
    fs::remove_file(&backup).unwrap();
    fs::write(&path, &original).unwrap();
    assert!(CursorAdapter::remove_legacy_entries_at(&path, &shared).unwrap());
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let servers = value["mcpServers"].as_object().unwrap();
    assert!(!servers.contains_key("ccpanes"));
    assert!(!servers.contains_key("shared-a"));
    // 被用户改过（加了 headers）的同名条目不是我们写的原样，保留
    assert!(servers.contains_key("shared-b"));
    assert!(servers.contains_key("context7"));
    assert!(!CursorAdapter::remove_legacy_entries_at(&path, &shared).unwrap());
}

#[test]
fn remove_ccpanes_only_managed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp.json");
    fs::write(
        &path,
        r#"{"mcpServers":{"ccpanes":{"url":"http://127.0.0.1:9/mcp?token=x"},"other":{"url":"https://x"}}}"#,
    )
    .unwrap();
    assert!(CursorAdapter::remove_ccpanes_entry_at(&path).unwrap());
    let content = fs::read_to_string(&path).unwrap();
    assert!(!content.contains("ccpanes"));
    assert!(content.contains("other"));
}

#[test]
fn is_ccpanes_url_signature() {
    assert!(CursorAdapter::is_ccpanes_mcp_url(
        "http://127.0.0.1:1/mcp?token=a"
    ));
    assert!(!CursorAdapter::is_ccpanes_mcp_url(
        "https://example.com/mcp"
    ));
}

#[test]
#[cfg(windows)]
fn build_command_windows_cmd_override_is_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let shim = dir.path().join("cursor-agent.cmd");
    fs::write(&shim, "@echo off\r\necho stub\r\n").unwrap();
    let adapter = CursorAdapter::new();
    let ctx = test_context(Some(shim.to_str().unwrap()));
    let result = adapter.build_command(&ctx).unwrap();
    assert_eq!(result.command, "cmd.exe");
    assert_eq!(result.args.first().map(String::as_str), Some("/c"));
    assert!(result.args.iter().any(|arg| arg == "--trust"));
}
