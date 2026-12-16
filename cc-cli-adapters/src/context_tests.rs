use super::*;
#[cfg(windows)]
use crate::tests_support::{fresh_dir, NPM_SHIM_CMD};

fn test_context(executable_override: Option<&str>) -> CliAdapterContext {
    CliAdapterContext {
        session_id: "test-session".to_string(),
        project_path: "/tmp/project".to_string(),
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
fn context_resolve_command_prefers_trimmed_override() {
    let ctx = test_context(Some("  C:\\Tools\\claude-wrapper.exe  "));

    assert_eq!(
        ctx.resolve_command("definitely-not-installed").unwrap(),
        "C:\\Tools\\claude-wrapper.exe"
    );
}

#[test]
fn context_resolve_command_strips_wrapping_quotes_from_override() {
    let ctx = test_context(Some(
        r#"  "C:\Program Files\claude-wrapper\claude-wrapper.exe"  "#,
    ));

    assert_eq!(
        ctx.resolve_command("definitely-not-installed").unwrap(),
        r"C:\Program Files\claude-wrapper\claude-wrapper.exe"
    );
}

#[test]
fn context_resolve_command_ignores_blank_override() {
    let ctx = test_context(Some("  "));

    let err = ctx.resolve_command("definitely-not-installed").unwrap_err();
    assert!(err
        .to_string()
        .contains("definitely-not-installed CLI not found"));
}

#[cfg(windows)]
#[test]
fn resolve_launch_rewrites_explicit_batch_override() {
    let dir = fresh_dir("override_rewrite");
    let shim = dir.join("opencode.cmd");
    std::fs::write(&shim, NPM_SHIM_CMD).unwrap();
    let node = dir.join("node.exe");
    std::fs::write(&node, b"").unwrap();
    let entry = dir
        .join("node_modules")
        .join("opencode-ai")
        .join("bin")
        .join("opencode");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, b"").unwrap();

    let ctx = test_context(Some(&shim.to_string_lossy()));
    let (command, args) = ctx
        .resolve_launch("unused", vec!["--version".to_string()])
        .unwrap();
    assert_eq!(command, node.to_string_lossy());
    assert_eq!(
        args,
        vec![
            entry.to_string_lossy().into_owned(),
            "--version".to_string()
        ]
    );
}
