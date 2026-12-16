use super::*;

#[test]
fn test_classify_claude_cli() {
    assert_eq!(
        ProcessMonitorService::classify_process("claude", "claude chat"),
        Some(ClaudeProcessType::ClaudeCli)
    );
    assert_eq!(
        ProcessMonitorService::classify_process("claude.exe", "claude.exe --help"),
        Some(ClaudeProcessType::ClaudeCli)
    );
}

#[test]
fn test_classify_claude_node() {
    assert_eq!(
        ProcessMonitorService::classify_process(
            "node",
            "node /path/to/@anthropic/claude-code/cli.js"
        ),
        Some(ClaudeProcessType::ClaudeNode)
    );
    assert_eq!(
        ProcessMonitorService::classify_process("node.exe", "node.exe C:\\Users\\test\\AppData\\Roaming\\npm\\node_modules\\@anthropic-ai\\claude-code\\cli.mjs"),
        Some(ClaudeProcessType::ClaudeNode)
    );
}

#[test]
fn test_classify_mcp_server() {
    assert_eq!(
        ProcessMonitorService::classify_process("node", "node /path/to/mcp-server/index.js"),
        Some(ClaudeProcessType::McpServer)
    );
}

#[test]
fn test_classify_unrelated_node() {
    assert_eq!(
        ProcessMonitorService::classify_process("node", "node /path/to/my-app/server.js"),
        None
    );
    // "mcp" 子串不再误匹配，需要 "mcp-server" / "mcp_server"
    assert_eq!(
        ProcessMonitorService::classify_process("node", "node /path/to/my-amcp-tool.js"),
        None
    );
}

#[test]
fn test_classify_unrelated_process() {
    assert_eq!(
        ProcessMonitorService::classify_process("firefox", "firefox https://example.com"),
        None
    );
}
