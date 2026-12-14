//! 经持久化派发进入管线时的 TaskBinding 记账：派发环境变量、建会话后提前挂上会话。
use super::*;

pub fn dispatch_task_environment(
    binding_id: Option<&str>,
    dispatch_task_id: Option<&str>,
) -> Option<HashMap<String, String>> {
    let mut env = HashMap::new();
    if let Some(binding_id) = binding_id.filter(|value| !value.trim().is_empty()) {
        env.insert(
            "CC_PANES_TASK_BINDING_ID".to_string(),
            binding_id.to_string(),
        );
    }
    if let Some(dispatch_task_id) = dispatch_task_id.filter(|value| !value.trim().is_empty()) {
        env.insert(
            "CC_PANES_DISPATCH_TASK_ID".to_string(),
            dispatch_task_id.to_string(),
        );
    }
    (!env.is_empty()).then_some(env)
}

/// Attach the PTY as soon as the launcher has created it.
///
/// `dispatch_task` performs a second, metadata-complete update after
/// `launch_task` returns. This earlier update closes the window in which a
/// very short-lived worker could emit `terminal-exit` while its durable
/// binding still had no session id.
pub fn mark_dispatch_binding_started(
    task_binding_service: &crate::services::TaskBindingService,
    binding_id: &str,
    session_id: &str,
) -> std::result::Result<TaskBinding, String> {
    let existing = task_binding_service
        .get(binding_id)
        .map_err(|error| format!("查询任务派发绑定失败: {}", error))?
        .ok_or_else(|| format!("TaskBinding '{}' 不存在", binding_id))?;
    task_binding_service
        .update(
            binding_id,
            UpdateTaskBindingRequest {
                session_id: Some(session_id.to_string()),
                status: dispatch_running_status(existing.status),
                ..Default::default()
            },
        )
        .map_err(|error| format!("提前回填任务派发会话失败: {}", error))
}

pub fn dispatch_running_status(status: TaskBindingStatus) -> Option<TaskBindingStatus> {
    match status {
        // A terminal lifecycle event may have won the race with the response
        // path. Never resurrect a durable terminal outcome.
        TaskBindingStatus::Completed | TaskBindingStatus::Failed => None,
        TaskBindingStatus::Pending | TaskBindingStatus::Running | TaskBindingStatus::Waiting => {
            Some(TaskBindingStatus::Running)
        }
    }
}
