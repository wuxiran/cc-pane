//! `session/status_wait.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
use cc_panes_orchestrator::service::status_wait::*;

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn session_status_json_reports_pending_approval_and_tool_fields() {
        let mut info = wait_test_status("pty-1", SessionStatus::WaitingInput);
        info.current_tool_name = Some("mcp__ccpanes__update_task_binding".to_string());
        let status = QueriedSessionStatus {
            info,
            pending_approval: Some("Allow the ccpanes MCP server to run tool \"x\"?".to_string()),
        };
        let value = session_status_json(&status);
        assert_eq!(value["status"], "waitingInput");
        assert_eq!(
            value["currentToolName"],
            "mcp__ccpanes__update_task_binding"
        );
        assert_eq!(
            value["pendingApproval"],
            "Allow the ccpanes MCP server to run tool \"x\"?"
        );
        assert!(value.get("currentToolSummary").is_none());

        let plain = QueriedSessionStatus {
            info: wait_test_status("pty-2", SessionStatus::Idle),
            pending_approval: None,
        };
        let value = session_status_json(&plain);
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["lastOutputAt", "sessionId", "status"]);
    }

    // ---- docs/121 3.2 特征测试：wait 观测搬进 core 之前锁住现状 ----
}
