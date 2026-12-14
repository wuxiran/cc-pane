//! `dispatch/task_status.rs` 的单元测试（docs/123 S6 第三片）：实现搬进了 `cc-panes-orchestrator`，这些测试
//! 要 src-tauri 的测试夹具（`test_support`：`TestApp` / `AppState::for_test`），原样留在桌面。
//! 外层补齐原文件的作用域（被测模块 + 原文件的导入），内层 `mod tests` 逐字未改。
use super::*;
#[cfg(test)]
use cc_panes_core::services::session_launch::cleanup_stale_tasks_at;
use cc_panes_orchestrator::service::task_status::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_task_status_from_session_status_maps_live_states() {
        use cc_panes_core::services::terminal_service::SessionStatus;

        assert_eq!(
            task_status_from_session_status(SessionStatus::Initializing),
            "launching"
        );
        assert_eq!(
            task_status_from_session_status(SessionStatus::ToolRunning),
            "running"
        );
        assert_eq!(
            task_status_from_session_status(SessionStatus::WaitingInput),
            "waitingInput"
        );
        assert_eq!(
            task_status_from_session_status(SessionStatus::Exited),
            "exited"
        );
    }

    #[test]
    fn task_dispatch_status_response_top_level_keys() {
        let dispatch_envelope: TaskDispatchEnvelope = serde_json::from_value(serde_json::json!({
            "version": 1,
            "taskId": "task-1",
            "resolvedCliTool": "codex",
            "projectPath": "/p",
            "mode": "prompt",
            "mcp": { "supported": true, "canControlOrchestration": true, "canReportResult": true },
        }))
        .unwrap();
        let response = TaskDispatchStatusResponse {
            binding: super::super::test_support::test_pending_report_worker("b-1"),
            dispatch_envelope,
        };
        let value = serde_json::to_value(&response).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        // get_task_status(bindingId) 的返回契约：键名 binding / dispatchEnvelope。
        assert_eq!(keys, vec!["binding", "dispatchEnvelope"]);
        assert_eq!(value["binding"]["id"], "b-1");
        assert_eq!(value["dispatchEnvelope"]["taskId"], "task-1");
        assert_eq!(value["dispatchEnvelope"]["resolvedCliTool"], "codex");
    }

    #[test]
    fn test_cleanup_stale_tasks_removes_exited_tasks() {
        let created_at = std::time::Instant::now();
        let mut tasks = HashMap::from([(
            "task-1".to_string(),
            TaskStatus {
                task_id: "task-1".to_string(),
                session_id: "session-1".to_string(),
                status: "exited".to_string(),
                error: None,
                created_at,
            },
        )]);

        // 用"未来的 now"判定过期，避免在 uptime 不足的 CI 虚拟机上构造过去 Instant 下溢
        cleanup_stale_tasks_at(
            &mut tasks,
            created_at + std::time::Duration::from_secs(31 * 60),
        );

        assert!(tasks.is_empty());
    }
}
