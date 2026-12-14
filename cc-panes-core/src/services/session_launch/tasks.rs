//! 启动任务表（`get_task_status(taskId)` / `/api/task-status` 的数据源）：登记 `launching`、过期清理。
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

/// L2: 清理已完成/超时/错误的旧任务（30 分钟淘汰）
pub fn cleanup_stale_tasks(tasks: &mut HashMap<String, TaskStatus>) {
    cleanup_stale_tasks_at(tasks, std::time::Instant::now());
}

/// 注入 now 以便单测（CI 新虚拟机 uptime 短，构造"过去的 Instant"会下溢 panic）
pub fn cleanup_stale_tasks_at(tasks: &mut HashMap<String, TaskStatus>, now: std::time::Instant) {
    let ttl = std::time::Duration::from_secs(30 * 60);
    tasks.retain(|_, t| {
        let is_terminal = matches!(
            t.status.as_str(),
            "completed" | "error" | "timeout" | "exited"
        );
        !(is_terminal && now.saturating_duration_since(t.created_at) > ttl)
    });
}

/// 记录 `launching` 任务状态（`get_task_status(taskId)` / `/api/task-status` 的数据源）并清理旧任务。
pub fn record_launching_task(
    tasks: &Mutex<HashMap<String, TaskStatus>>,
    task_id: &str,
    session_id: &str,
) {
    let mut tasks = tasks.lock().unwrap_or_else(|e| e.into_inner());
    cleanup_stale_tasks(&mut tasks);
    tasks.insert(
        task_id.to_string(),
        TaskStatus {
            task_id: task_id.to_string(),
            session_id: session_id.to_string(),
            status: "launching".to_string(),
            error: None,
            created_at: std::time::Instant::now(),
        },
    );
}
