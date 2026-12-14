//! 工作台 MCP 工具（docs/118 §7.5、docs/119 §4）：读任务表 / 读单张卡 / 建任务。
//!
//! 返回格式都是 `ccpanes.task-thread/1`。agent 通过 `workbench_create_task({ parent })`
//! 只能给自己那张卡建子任务，且限频（docs/119 §4「普通 agent：只建不启动、限频」）。
use super::*;
use cc_panes_core::models::workbench::{
    CreateWorkbenchTaskRequest, ListWorkbenchTasksQuery, TaskThread, ThreadPane, WorkbenchState,
};
use cc_panes_core::services::WorkbenchService;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// 每个调用方在 [`CREATE_RATE_WINDOW`] 内最多建这么多张卡。
const CREATE_RATE_LIMIT: usize = 10;
const CREATE_RATE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 补齐 `sessions[].pane` 时等前端回包的上限；超时就不填（契约允许 pane 为空）。
const PANE_QUERY_TIMEOUT: Duration = Duration::from_secs(2);

static CREATE_HISTORY: std::sync::LazyLock<Mutex<HashMap<String, Vec<Instant>>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpWorkbenchListParams {
    /// 带上已归档的任务（默认不带）
    #[serde(default)]
    include_archived: bool,
    /// 只看这个工作空间
    #[serde(default)]
    workspace: Option<String>,
    /// 只看这些状态：needs_you | running | parked | done | archived
    #[serde(default)]
    states: Option<Vec<String>>,
    /// brief（默认：标题 / 状态 / 需要你 / 现在）| full（完整 task-thread/1）
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpWorkbenchGetParams {
    /// 任务 id；不传 = 调用方会话当前所在的那张卡
    #[serde(default)]
    task_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpWorkbenchCreateParams {
    /// 任务标题
    title: String,
    /// 一句话目标
    #[serde(default)]
    goal: Option<String>,
    /// 父任务 id（最多两层）。agent 只能填自己当前所在的那张卡
    #[serde(default)]
    parent: Option<String>,
    /// 紧接在哪个任务之后（接续）
    #[serde(default)]
    follows: Option<String>,
    /// 项目路径；不传 = 调用方会话的项目
    #[serde(default)]
    project_path: Option<String>,
}

fn workbench_service(state: &AppState) -> Result<Arc<WorkbenchService>, String> {
    state
        .late_services
        .workbench
        .get()
        .ok_or_else(|| "workbench service unavailable".to_string())
}

fn parse_states(raw: Option<Vec<String>>) -> Result<Option<Vec<WorkbenchState>>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    raw.into_iter()
        .map(|value| {
            serde_json::from_value::<WorkbenchState>(Value::String(value.clone())).map_err(|_| {
                format!("未知状态 '{value}'（可选 needs_you/running/parked/done/archived）")
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// brief 版本：助手扫读用（docs/119 §3 `detail: "brief"`）。
fn brief(thread: &TaskThread) -> Value {
    json!({
        "id": thread.id,
        "title": thread.title,
        "state": thread.state,
        "needsYou": thread.needs_you,
        "progress": { "now": thread.progress.now },
        "project": thread.project,
        "relations": { "parent": thread.relations.parent, "follows": thread.relations.follows },
        "sessions": thread.sessions.iter().map(|session| json!({
            "sessionId": session.session_id,
            "cli": session.cli,
            "role": session.role,
            "alive": session.alive,
        })).collect::<Vec<_>>(),
        "lastTouchedAt": thread.last_touched_at,
    })
}

/// 从前端面板查询回包里取 sessionId → 位置。兼容 `{ layouts: [{ panes }] }` 与顶层 `{ panes }`。
pub(super) fn pane_index(payload: &Value) -> HashMap<String, ThreadPane> {
    let mut index = HashMap::new();
    let mut visit = |layout_id: Option<&str>, layout_name: Option<&str>, panes: &Value| {
        for pane in panes.as_array().into_iter().flatten() {
            let pane_id = pane.get("paneId").and_then(Value::as_str);
            for tab in pane
                .get("tabs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let tab_id = tab.get("id").and_then(Value::as_str);
                let mut sessions: Vec<&str> = Vec::new();
                if let Some(session) = tab.get("sessionId").and_then(Value::as_str) {
                    sessions.push(session);
                }
                for extra in tab
                    .get("terminalSessionIds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(session) = extra.as_str() {
                        sessions.push(session);
                    }
                }
                for session in sessions {
                    index
                        .entry(session.to_string())
                        .or_insert_with(|| ThreadPane {
                            layout_id: layout_id.map(str::to_string),
                            layout_name: layout_name.map(str::to_string),
                            pane_id: pane_id.map(str::to_string),
                            tab_id: tab_id.map(str::to_string),
                        });
                }
            }
        }
    };
    for layout in payload
        .get("layouts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = layout.get("id").and_then(Value::as_str);
        let name = layout.get("name").and_then(Value::as_str);
        if let Some(panes) = layout.get("panes") {
            visit(id, name, panes);
        }
    }
    if let Some(panes) = payload.get("panes") {
        visit(None, None, panes);
    }
    index
}

/// 限频：返回 `Err` 表示超了。
fn check_create_rate(caller: &str, now: Instant) -> Result<(), String> {
    let mut history = CREATE_HISTORY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entries = history.entry(caller.to_string()).or_default();
    entries.retain(|at| now.duration_since(*at) < CREATE_RATE_WINDOW);
    if entries.len() >= CREATE_RATE_LIMIT {
        return Err(format!(
            "建卡过于频繁：每 {} 分钟最多 {CREATE_RATE_LIMIT} 张",
            CREATE_RATE_WINDOW.as_secs() / 60
        ));
    }
    entries.push(now);
    Ok(())
}

#[tool_router(router = workbench_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 工作台任务表（docs/118）：每件事的状态（needs_you/running/parked）、在等你什么、停在哪。默认 brief、不含归档。
    #[tool]
    async fn workbench_list_tasks(
        &self,
        Parameters(params): Parameters<McpWorkbenchListParams>,
    ) -> String {
        let service = match workbench_service(&self.state) {
            Ok(service) => service,
            Err(error) => return format!("错误: {error}"),
        };
        let states = match parse_states(params.states) {
            Ok(states) => states,
            Err(error) => return format!("错误: {error}"),
        };
        let query = ListWorkbenchTasksQuery {
            include_archived: params.include_archived,
            workspace: params.workspace,
            states,
        };
        let full = params.detail.as_deref() == Some("full");
        let result = tokio::task::spawn_blocking(move || service.list_threads(&query)).await;
        match result {
            Ok(Ok(threads)) => {
                let tasks: Vec<Value> = if full {
                    threads
                        .iter()
                        .filter_map(|thread| serde_json::to_value(thread).ok())
                        .collect()
                } else {
                    threads.iter().map(brief).collect()
                };
                let count = |state: WorkbenchState| {
                    threads
                        .iter()
                        .filter(|thread| thread.state == state)
                        .count()
                };
                json!({
                    "tasks": tasks,
                    "counts": {
                        "needsYou": count(WorkbenchState::NeedsYou),
                        "running": count(WorkbenchState::Running),
                        "parked": count(WorkbenchState::Parked),
                    },
                })
                .to_string()
            }
            Ok(Err(error)) => format!("错误: {error}"),
            Err(error) => format!("错误: {error}"),
        }
    }

    /// 读一张任务卡的完整脉络（ccpanes.task-thread/1）。不传 taskId = 你自己当前所在的那张卡。
    #[tool]
    async fn workbench_get_task(
        &self,
        Parameters(params): Parameters<McpWorkbenchGetParams>,
        extensions: Extensions,
    ) -> String {
        let service = match workbench_service(&self.state) {
            Ok(service) => service,
            Err(error) => return format!("错误: {error}"),
        };
        let caller_session = self
            .caller_launch_record(&extensions)
            .and_then(|record| record.pty_session_id);
        let lookup = service.clone();
        let result = tokio::task::spawn_blocking(move || {
            let task_id = match params.task_id {
                Some(id) => id,
                None => {
                    let session = caller_session.ok_or_else(|| {
                        "需要 taskId（调用方不是 CC-Panes 管理的会话）".to_string()
                    })?;
                    lookup
                        .task_id_of_session(&session)
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| "你的会话当前不属于任何任务".to_string())?
                }
            };
            lookup
                .get_thread(&task_id)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("任务 '{task_id}' 不存在"))
        })
        .await;
        let mut thread = match result {
            Ok(Ok(thread)) => thread,
            Ok(Err(error)) => return format!("错误: {error}"),
            Err(error) => return format!("错误: {error}"),
        };
        if let Ok(raw) = tab_messaging::query_frontend(
            self.state.ui.as_ref(),
            tab_messaging::PANES_QUERY_EVENT,
            PANE_QUERY_TIMEOUT,
        )
        .await
        {
            if let Ok(payload) = serde_json::from_str::<Value>(&raw) {
                let index = pane_index(&payload);
                for session in &mut thread.sessions {
                    session.pane = index.get(&session.session_id).cloned();
                }
            }
        }
        serde_json::to_string(&thread).unwrap_or_else(|error| format!("错误: {error}"))
    }

    /// 在工作台建一张任务卡（只建不启动）。parent 只能是你自己当前所在的那张卡；限频。
    #[tool]
    async fn workbench_create_task(
        &self,
        Parameters(params): Parameters<McpWorkbenchCreateParams>,
        extensions: Extensions,
    ) -> String {
        let service = match workbench_service(&self.state) {
            Ok(service) => service,
            Err(error) => return format!("错误: {error}"),
        };
        let caller = self.caller_launch_record(&extensions);
        let caller_key = caller
            .as_ref()
            .and_then(|record| record.pty_session_id.clone())
            .unwrap_or_else(|| "external".to_string());
        let result = tokio::task::spawn_blocking(move || {
            let own_task = match caller
                .as_ref()
                .and_then(|record| record.pty_session_id.as_deref())
            {
                Some(session) => service
                    .task_id_of_session(session)
                    .map_err(|error| error.to_string())?,
                None => None,
            };
            if caller.is_some() {
                if let Some(parent) = params.parent.as_deref() {
                    if own_task.as_deref() != Some(parent) {
                        return Err("parent 只能是你自己当前所在的那张卡".to_string());
                    }
                }
            }
            let project_path = params
                .project_path
                .or_else(|| caller.as_ref().map(|record| record.project_path.clone()))
                .filter(|path| !path.trim().is_empty())
                .ok_or_else(|| "需要 projectPath".to_string())?;
            check_create_rate(&caller_key, Instant::now())?;
            service
                .create_task(CreateWorkbenchTaskRequest {
                    title: params.title,
                    goal: params.goal,
                    project_path,
                    workspace_name: caller.and_then(|record| record.workspace_name),
                    parent: params.parent,
                    follows: params.follows,
                    pending_cli: None,
                    origin: Some("agent".to_string()),
                })
                .map_err(|error| error.to_string())
        })
        .await;
        match result {
            Ok(Ok(thread)) => {
                serde_json::to_string(&thread).unwrap_or_else(|error| format!("错误: {error}"))
            }
            Ok(Err(error)) => format!("错误: {error}"),
            Err(error) => format!("错误: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_index_reads_layout_payload() {
        let payload = json!({
            "currentLayoutId": "l1",
            "layouts": [{
                "id": "l1", "name": "主线",
                "panes": [{ "paneId": "p1", "tabs": [
                    { "id": "t1", "sessionId": "s1", "terminalSessionIds": ["s1", "s2"] }
                ]}]
            }]
        });
        let index = pane_index(&payload);
        let pane = index.get("s2").expect("split leaf indexed");
        assert_eq!(pane.layout_name.as_deref(), Some("主线"));
        assert_eq!(pane.pane_id.as_deref(), Some("p1"));
        assert_eq!(pane.tab_id.as_deref(), Some("t1"));
        assert!(index.contains_key("s1"));
    }

    #[test]
    fn parse_states_rejects_unknown_values() {
        assert_eq!(
            parse_states(Some(vec!["needs_you".into()])).unwrap(),
            Some(vec![WorkbenchState::NeedsYou])
        );
        assert!(parse_states(Some(vec!["blocked".into()])).is_err());
        assert_eq!(parse_states(None).unwrap(), None);
    }

    #[test]
    fn create_rate_limit_applies_per_caller() {
        let now = Instant::now();
        let caller = format!("rate-test-{}", uuid::Uuid::new_v4());
        for _ in 0..CREATE_RATE_LIMIT {
            check_create_rate(&caller, now).unwrap();
        }
        assert!(check_create_rate(&caller, now).is_err());
        let other = format!("rate-test-{}", uuid::Uuid::new_v4());
        assert!(check_create_rate(&other, now).is_ok());
    }
}
