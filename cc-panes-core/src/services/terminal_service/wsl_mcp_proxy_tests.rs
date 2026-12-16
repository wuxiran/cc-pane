use super::*;
use cc_cli_adapters::launch_args::{LaunchArgsInput, LaunchRuntime};

#[test]
fn uses_direct_cmd_child_with_separate_arguments() {
    let invocation = cc_cli_adapters::McpProxyInvocation {
        command: r"C:\Program Files\CC Panes\cc-panes-ctl.exe".to_string(),
        args: vec![
            "--data-dir".to_string(),
            r"D:\CC Panes Data".to_string(),
            "mcp-proxy".to_string(),
            "--launch-id".to_string(),
            "launch-42".to_string(),
        ],
    };

    let wrapped = wrap_windows_invocation(invocation, "/mnt/c/Windows/System32/cmd.exe").unwrap();

    assert_eq!(wrapped.command, "/mnt/c/Windows/System32/cmd.exe");
    assert_eq!(
        wrapped.args,
        vec![
            "/D",
            "/C",
            "call",
            r"C:\Program Files\CC Panes\cc-panes-ctl.exe",
            "--data-dir",
            r"D:\CC Panes Data",
            "mcp-proxy",
            "--launch-id",
            "launch-42",
        ]
    );
    assert!(!wrapped.args.iter().any(|arg| arg == "start"));
}

#[test]
fn rejects_cmd_expansion_and_line_breaks() {
    for hostile in ["%TEMP%", "line\nbreak", "quoted\"value", r"D:\A&B"] {
        let invocation = cc_cli_adapters::McpProxyInvocation {
            command: "/opt/cc-panes-ctl".to_string(),
            args: vec![hostile.to_string()],
        };
        assert!(wrap_windows_invocation(invocation, "/mnt/c/cmd.exe").is_err());
    }
}

#[test]
fn preserves_trailing_backslash_as_a_separate_argument() {
    let invocation = cc_cli_adapters::McpProxyInvocation {
        command: r"C:\cc-panes-ctl.exe".to_string(),
        args: vec!["--data-dir".to_string(), "D:\\".to_string()],
    };

    let wrapped = wrap_windows_invocation(invocation, "/mnt/c/cmd.exe").unwrap();

    assert_eq!(wrapped.args.last().map(String::as_str), Some("D:\\"));
}

#[test]
fn codex_overrides_precede_resume() {
    let proxy = cc_cli_adapters::McpProxyInvocation {
        command: "/mnt/c/Windows/System32/cmd.exe".to_string(),
        args: vec!["/D".to_string(), "/C".to_string(), "call".to_string()],
    };
    let options = std::collections::HashMap::new();
    let mut input = LaunchArgsInput::new(LaunchRuntime::Wsl, "/home/u/app", &options);
    push_codex_overrides(&mut input.mcp_args, &proxy);
    input.resume_id = Some("session-123");
    let adapter = cc_cli_adapters::CodexAdapter::new();
    let args = cc_cli_adapters::CliToolAdapter::launch_args(&adapter, &input)
        .unwrap()
        .args;

    let resume = args.iter().position(|arg| arg == "resume").unwrap();
    assert!(args[..resume]
        .iter()
        .any(|arg| arg.starts_with("mcp_servers.ccpanes.command=")));
    assert!(args[..resume]
        .iter()
        .any(|arg| arg.starts_with("mcp_servers.ccpanes.args=")));
    assert!(!args[resume..].iter().any(|arg| arg == "-c"));
}

#[test]
fn disabled_interop_error_is_actionable() {
    let message = interop_error("Ubuntu").to_string();
    assert!(message.contains("cmd.exe"));
    assert!(message.contains("enabled=true"));
    assert!(message.contains("appendWindowsPath=true"));
    assert!(message.contains("CCPANES_MCP_PROXY"));
}
