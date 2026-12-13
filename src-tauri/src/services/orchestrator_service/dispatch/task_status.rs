//! 任务状态：`get_task_status` 工具（`task_status_tool_router`）、TaskBinding 派发状态查询，
//! 以及启动任务表的状态刷新与过期清理。
use super::*;

/// 任务状态
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatus {
    pub task_id: String,
    pub session_id: String,
    pub status: String,
    pub error: Option<String>,
    /// 创建时间，用于定期清理已完成任务（不序列化）
    #[serde(skip)]
    pub created_at: std::time::Instant,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpGetTaskStatusParams {
    /// launch_task 返回的 taskId
    #[serde(rename = "taskId")]
    task_id: Option<String>,
    /// 或传 bindingId：返回 TaskBinding 及其派发信封（原 get_task_dispatch）
    #[serde(rename = "bindingId")]
    binding_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskDispatchStatusResponse {
    binding: TaskBinding,
    dispatch_envelope: TaskDispatchEnvelope,
}

#[tool_router(router = task_status_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 查任务状态：传 taskId 看启动状态；传 bindingId 看 TaskBinding 与派发信封。
    #[tool]
    async fn get_task_status(
        &self,
        Parameters(params): Parameters<McpGetTaskStatusParams>,
    ) -> String {
        if let Some(binding_id) = params.binding_id.as_deref() {
            return self.task_dispatch_status(binding_id);
        }
        let Some(task_id) = params.task_id.as_deref() else {
            return "错误: 需要 taskId 或 bindingId".to_string();
        };
        debug!(task_id, "mcp::get_task_status");
        let statuses = query_all_session_statuses(&self.state).await.ok();
        let mut tasks = self.state.tasks.lock().unwrap_or_else(|e| e.into_inner());
        match tasks.get_mut(task_id) {
            Some(status) => {
                if let Some(statuses) = statuses.as_deref() {
                    refresh_task_status(status, statuses);
                }
                serde_json::json!({
                    "taskId": status.task_id,
                    "sessionId": status.session_id,
                    "status": status.status,
                    "error": status.error,
                })
                .to_string()
            }
            None => {
                format!("错误: 任务 '{}' 不存在", task_id)
            }
        }
    }

    /// bindingId → TaskBinding + 解析后的派发信封（get_task_status 与 get_task_dispatch 共用）。
    pub(super) fn task_dispatch_status(&self, binding_id: &str) -> String {
        debug!(binding_id, "mcp::get_task_dispatch");
        let binding = match self.state.task_binding_service.get(binding_id) {
            Ok(Some(binding)) => binding,
            Ok(None) => return format!("错误: TaskBinding '{}' 不存在", binding_id),
            Err(error) => return format!("错误: 查询 TaskBinding 失败: {}", error),
        };
        let dispatch_envelope = match dispatch_envelope_from_binding(&binding) {
            Ok(envelope) => envelope,
            Err(error) => return format!("错误: {}", error),
        };
        if dispatch_envelope.binding_id.as_deref() != Some(binding.id.as_str()) {
            return format!(
                "错误: TaskBinding '{}' 的派发信封 bindingId 不匹配",
                binding_id
            );
        }
        serde_json::to_string(&TaskDispatchStatusResponse {
            binding,
            dispatch_envelope,
        })
        .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error))
    }
}

/// L2: 清理已完成/超时/错误的旧任务（30 分钟淘汰）
pub(super) fn cleanup_stale_tasks(tasks: &mut HashMap<String, TaskStatus>) {
    cleanup_stale_tasks_at(tasks, std::time::Instant::now());
}

/// 注入 now 以便单测（CI 新虚拟机 uptime 短，构造"过去的 Instant"会下溢 panic）
pub(super) fn cleanup_stale_tasks_at(
    tasks: &mut HashMap<String, TaskStatus>,
    now: std::time::Instant,
) {
    let ttl = std::time::Duration::from_secs(30 * 60);
    tasks.retain(|_, t| {
        let is_terminal = matches!(
            t.status.as_str(),
            "completed" | "error" | "timeout" | "exited"
        );
        !(is_terminal && now.saturating_duration_since(t.created_at) > ttl)
    });
}

pub(super) fn task_status_from_session_status(
    status: cc_panes_core::services::terminal_service::SessionStatus,
) -> &'static str {
    use cc_panes_core::services::terminal_service::SessionStatus;

    match status {
        SessionStatus::Initializing => "launching",
        SessionStatus::Thinking | SessionStatus::ToolRunning | SessionStatus::Compacting => {
            "running"
        }
        SessionStatus::Active => "running",
        SessionStatus::WaitingInput => "waitingInput",
        SessionStatus::Idle => "idle",
        SessionStatus::Error => "error",
        SessionStatus::Exited => "exited",
    }
}

pub(super) fn refresh_task_status(task: &mut TaskStatus, statuses: &[SessionStatusInfo]) {
    match statuses
        .iter()
        .find(|status| status.session_id == task.session_id)
    {
        Some(status) => {
            task.status = task_status_from_session_status(status.status).to_string();
            if status.status == cc_panes_core::services::terminal_service::SessionStatus::Error
                && task.error.is_none()
            {
                task.error = Some("session reported error".to_string());
            }
        }
        None if !matches!(
            task.status.as_str(),
            "completed" | "error" | "timeout" | "exited"
        ) =>
        {
            task.status = "exited".to_string();
        }
        None => {}
    }
}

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
