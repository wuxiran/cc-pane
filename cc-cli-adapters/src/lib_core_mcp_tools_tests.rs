use super::{ccpanes_enabled_tools_override, CORE_MCP_TOOLS};

#[test]
fn enabled_tools_override_is_core_allowlist() {
    let value = ccpanes_enabled_tools_override();
    assert!(value.starts_with("mcp_servers.ccpanes.enabled_tools=["));
    assert!(value.contains("\"dispatch_task\""));
    assert!(value.contains("\"get_session_output\""));
    assert!(!value.contains("\"create_workspace\""));
    assert!(!value.contains("\"launch_task\""));
    let mut sorted = CORE_MCP_TOOLS.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        CORE_MCP_TOOLS.len(),
        "CORE_MCP_TOOLS 有重复项"
    );
}
