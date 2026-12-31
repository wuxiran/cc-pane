use super::*;

#[test]
fn read_only_leaders_cannot_shell_edit_or_forward_writes() {
    for name in [
        "Write",
        "Edit",
        "NotebookEdit",
        "Bash",
        "Agent",
        "mcp__other__write",
        "mcp__ccpanes__write_to_session",
    ] {
        assert!(!native_allowed(name));
    }
    assert!(native_allowed("Read"));
    assert!(native_allowed("mcp__ccpanes__dispatch_task"));
    assert!(coordination("send_to_worker"));
    assert!(!coordination("submit_to_session"));
    assert!(!coordination("open_terminal_tab"));
    assert!(!coordination("delete_task_binding"));
}
