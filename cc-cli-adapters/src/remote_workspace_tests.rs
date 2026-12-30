use super::*;
use crate::claude::tests::test_context;
use crate::{ClaudeAdapter, CliToolAdapter};
use serde_json::json;

fn workspace(marker: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(MARKER_FILE), marker).unwrap();
    dir
}

const VALID: &str = r#"{"machineId":"m1","machineName":"5090","path":"D:\\work"}"#;

#[test]
fn marker_is_optional_but_never_silently_ignored_when_broken() {
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(read_marker(plain.path()).unwrap(), None);
    assert_eq!(read_marker(&plain.path().join("missing")).unwrap(), None);
    let dir = workspace(VALID);
    assert_eq!(read_marker(dir.path()).unwrap().unwrap().path, r"D:\work");
    assert!(read_marker(workspace("{").path()).is_err());
    assert!(
        read_marker(workspace(r#"{"machineId":"","machineName":"x","path":"/a"}"#).path()).is_err()
    );
}

#[test]
fn remote_session_swaps_local_tools_for_remote_ones() {
    let dir = workspace(VALID);
    let data = tempfile::tempdir().unwrap();
    let mut ctx = test_context(Some("/opt/bin/custom-claude"));
    ctx.project_path = dir.path().to_string_lossy().into_owned();
    ctx.data_dir = data.path().to_path_buf();
    // 启动档关掉全部 MCP、开隔离时，远端工具仍然必须在：否则会话什么也做不了
    ctx.skip_mcp = true;
    ctx.disable_unlisted_mcp_servers = true;
    ctx.adapter_options
        .insert(CTL_OPTION.to_string(), json!("/opt/bin/cc-panes-ctl"));

    let result = ClaudeAdapter::new().build_command(&ctx).unwrap();
    // 自定义启动器（换凭证的方式之一）照常生效
    assert_eq!(result.command, "/opt/bin/custom-claude");
    let denied = result
        .args
        .iter()
        .find(|arg| arg.starts_with("--disallowedTools="))
        .unwrap();
    for tool in ["Bash", "Read", "Edit", "Write", "Glob", "Grep"] {
        assert!(denied.split(['=', ',']).any(|item| item == tool), "{tool}");
    }
    let allowed = result
        .args
        .iter()
        .find(|arg| arg.starts_with("--allowedTools="))
        .unwrap();
    for tool in ["run", "write", "edit"] {
        assert!(!allowed.contains(&format!("mcp__remote__{tool}")), "{tool}");
    }
    let at = result
        .args
        .iter()
        .position(|arg| arg == "--mcp-config")
        .unwrap();
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&result.args[at + 1]).unwrap()).unwrap();
    let server = &config["mcpServers"][MCP_SERVER_NAME];
    assert_eq!(server["command"], "/opt/bin/cc-panes-ctl");
    assert_eq!(server["args"][4], ctx.project_path.as_str());
    assert_eq!(config["mcpServers"].as_object().unwrap().len(), 1);
    // 位置参数（初始提示词）仍在最后
    assert_eq!(
        result.args[result.args.len() - 2..],
        ["--".to_string(), "hello".to_string()]
    );
}

#[test]
fn remote_session_refuses_to_start_without_remote_tools() {
    let dir = workspace(VALID);
    let mut ctx = test_context(Some("/opt/bin/claude"));
    ctx.project_path = dir.path().to_string_lossy().into_owned();
    assert!(ClaudeAdapter::new().build_command(&ctx).is_err());
}

#[test]
fn ordinary_sessions_keep_their_tools() {
    let result = ClaudeAdapter::new()
        .build_command(&test_context(Some("/opt/bin/claude")))
        .unwrap();
    assert!(!result.args.iter().any(|arg| arg.contains("allowedTools")));
}
