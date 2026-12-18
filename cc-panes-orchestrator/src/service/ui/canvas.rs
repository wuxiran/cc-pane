//! 工作台画布 MCP 工具：`canvas_get` 读画布、`canvas_edit` 改画布（右侧 AI 面板 / 任何会话都能用）。
//!
//! 画布状态（画布标签、卡片位置、手动区域框、绑定、自动整理开关）只在前端（canvasStore），
//! 所以这里不碰数据：校验参数后把命令经 `query_frontend` 往返交给前端执行，返回前端的回包
//! （执行后的画布摘要，或带原因的错误）。两个工具都是「桌面执行」集合里的成员。
//! 例外是卡片之间的连线：存在后端（工作台服务），由 [`super::canvas_links`] 读写并补进回包。
use super::canvas_links::{self, LINK_OPS};
use super::*;

/// 等前端回包的上限（与 list_panes 同级）。
pub const CANVAS_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// `canvas_edit` 支持的操作。
pub const CANVAS_OPS: &[&str] = &[
    "switch_sheet",
    "create_sheet",
    "add_tasks",
    "remove_tasks",
    "move_cards",
    "tidy",
    "set_auto_tidy",
    "create_zone",
    "bind",
    "unbind",
    "focus",
    "link",
    "unlink",
];

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CanvasCardMove {
    /// 任务 id
    pub task_id: String,
    /// 画布坐标 x
    pub x: f64,
    /// 画布坐标 y
    pub y: f64,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpCanvasGetParams {
    /// 画布 id；不传 = 当前画布（"all" = 全部任务）
    #[serde(default)]
    pub sheet_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpCanvasEditParams {
    /// 操作：switch_sheet（切画布，需 sheetId）| create_sheet（新建画布，需 name，可带 taskIds）|
    /// add_tasks / remove_tasks（把 taskIds 加进 / 移出画布，sheetId 不传 = 当前画布；「全部任务」画布不能增删）|
    /// move_cards（moves=[{taskId,x,y}]，会关掉自动整理）| tidy（整理当前画布）|
    /// set_auto_tidy（value=true/false）| create_zone（name + taskIds：建区域框并把这些卡收进去）|
    /// bind（taskIds 绑进 zoneId）| unbind（taskIds 解绑）| focus（taskId：居中并闪一下，打开详情面板）|
    /// link（from + to + kind：在两张卡之间连线，kind 缺省 flow）|
    /// unlink（linkId，或 from + to + kind：删线；父子线 = 清掉父任务，follows 只读不能删）
    pub op: String,
    #[serde(default)]
    pub sheet_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub task_ids: Option<Vec<String>>,
    #[serde(default)]
    pub moves: Option<Vec<CanvasCardMove>>,
    #[serde(default)]
    pub zone_id: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub value: Option<bool>,
    /// link / unlink：起点任务 id
    #[serde(default)]
    pub from: Option<String>,
    /// link / unlink：终点任务 id
    #[serde(default)]
    pub to: Option<String>,
    /// link / unlink：连线种类 flow（流程，A 完成后做 B）| parent（父子，from 是 to 的父任务）|
    /// related（关联，无向）
    #[serde(default)]
    pub kind: Option<String>,
    /// unlink：连线 id（canvas_get 的 links[].id）
    #[serde(default)]
    pub link_id: Option<String>,
}

fn non_empty(value: &Option<String>, field: &str, op: &str) -> std::result::Result<String, String> {
    match value.as_deref().map(str::trim) {
        Some(text) if !text.is_empty() => Ok(text.to_string()),
        _ => Err(format!("错误: {op} 需要 {field}")),
    }
}

fn ids(value: &Option<Vec<String>>, op: &str) -> std::result::Result<Vec<String>, String> {
    let list: Vec<String> = value
        .iter()
        .flatten()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if list.is_empty() {
        return Err(format!("错误: {op} 需要非空的 taskIds"));
    }
    Ok(list)
}

/// 校验 `canvas_edit` 参数并整理成发给前端的命令（camelCase JSON）。纯函数，便于测试。
pub fn build_canvas_edit_command(
    params: &McpCanvasEditParams,
) -> std::result::Result<serde_json::Value, String> {
    let op = params.op.trim();
    if !CANVAS_OPS.contains(&op) {
        return Err(format!(
            "错误: 未知 op `{op}`，可用: {}",
            CANVAS_OPS.join(" / ")
        ));
    }
    let sheet = params
        .sheet_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let command = match op {
        "switch_sheet" => {
            serde_json::json!({ "op": op, "sheetId": non_empty(&params.sheet_id, "sheetId", op)? })
        }
        "create_sheet" => serde_json::json!({
            "op": op,
            "name": non_empty(&params.name, "name", op)?,
            "taskIds": params.task_ids.clone().unwrap_or_default(),
        }),
        "add_tasks" | "remove_tasks" => {
            serde_json::json!({ "op": op, "sheetId": sheet, "taskIds": ids(&params.task_ids, op)? })
        }
        "move_cards" => {
            let moves = params.moves.clone().unwrap_or_default();
            if moves.is_empty() {
                return Err("错误: move_cards 需要非空的 moves".to_string());
            }
            if let Some(bad) = moves.iter().find(|m| !m.x.is_finite() || !m.y.is_finite()) {
                return Err(format!("错误: {} 的坐标不是有效数字", bad.task_id));
            }
            serde_json::json!({ "op": op, "moves": moves })
        }
        "tidy" => serde_json::json!({ "op": op }),
        "set_auto_tidy" => match params.value {
            Some(value) => serde_json::json!({ "op": op, "value": value }),
            None => return Err("错误: set_auto_tidy 需要 value（true / false）".to_string()),
        },
        "create_zone" => serde_json::json!({
            "op": op,
            "name": non_empty(&params.name, "name", op)?,
            "taskIds": ids(&params.task_ids, op)?,
        }),
        "bind" => serde_json::json!({
            "op": op,
            "zoneId": non_empty(&params.zone_id, "zoneId", op)?,
            "taskIds": ids(&params.task_ids, op)?,
        }),
        "unbind" => serde_json::json!({ "op": op, "taskIds": ids(&params.task_ids, op)? }),
        "focus" => {
            serde_json::json!({ "op": op, "taskId": non_empty(&params.task_id, "taskId", op)? })
        }
        // 连线不经前端，canvas_edit 在调用本函数前已经分走。
        "link" | "unlink" => return Err(format!("错误: {op} 由后端处理，不发给前端")),
        _ => unreachable!("op validated against CANVAS_OPS"),
    };
    Ok(command)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasCommandEvent {
    request_id: String,
    command: serde_json::Value,
}

/// 把一条画布命令交给前端并等回包。前端回包就是工具返回值。
pub async fn send_canvas_command(
    ui: &dyn ports::OrchestratorUi,
    command: serde_json::Value,
) -> String {
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = CanvasCommandEvent {
        request_id: request_id.clone(),
        command,
    };
    let query = ports::FrontendQuery {
        event: events::CANVAS_COMMAND,
        target: None,
        request_id,
        timeout: CANVAS_QUERY_TIMEOUT,
        on_emit_error: ports::OnEmitError::Abort,
    };
    match ui.query_frontend(query, &event).await {
        Ok(data) => data,
        Err(ports::FrontendQueryError::Timeout) => format!(
            "错误: 画布命令超时（{}秒），CC-Panes 桌面前端未响应",
            CANVAS_QUERY_TIMEOUT.as_secs()
        ),
        Err(ports::FrontendQueryError::Emit(error)) => {
            format!("错误: 画布命令发不出去（{error}），CC-Panes 桌面前端不在")
        }
        Err(_) => "错误: 前端响应通道已关闭".to_string(),
    }
}

fn workbench(state: &AppState) -> Option<Arc<cc_panes_core::services::WorkbenchService>> {
    state.late_services.workbench.get()
}

/// 给前端回包补 `links`；工作台服务不在 / 读失败时原样返回。
async fn with_links(state: &AppState, reply: String) -> String {
    let Some(service) = workbench(state) else {
        return reply;
    };
    match canvas_links::with_service(service, |svc| canvas_links::load_links(svc)).await {
        Ok((links, titles)) => canvas_links::attach_links(&reply, &links, &titles),
        Err(error) => {
            debug!(%error, "mcp::canvas links unavailable");
            reply
        }
    }
}

impl McpToolHandler {
    /// `canvas_edit` 的 link / unlink：改后端的连线，再回画布摘要（含 links）。
    async fn canvas_link_edit(&self, params: &McpCanvasEditParams) -> String {
        let edit = match canvas_links::parse_link_edit(
            params.op.trim(),
            params.from.as_deref(),
            params.to.as_deref(),
            params.kind.as_deref(),
            params.link_id.as_deref(),
        ) {
            Ok(edit) => edit,
            Err(error) => return error,
        };
        let Some(service) = workbench(&self.state) else {
            return "错误: workbench service unavailable".to_string();
        };
        let (field, result) = match canvas_links::with_service(service, move |svc| {
            canvas_links::apply_link_edit(svc, edit)
        })
        .await
        {
            Ok(done) => done,
            Err(error) => return error,
        };
        let summary = send_canvas_command(
            self.state.ui.as_ref(),
            serde_json::json!({ "op": "get", "sheetId": null }),
        )
        .await;
        let summary = with_links(&self.state, summary).await;
        match serde_json::from_str::<serde_json::Value>(&summary) {
            Ok(serde_json::Value::Object(mut object)) => {
                object.insert(field.to_string(), result);
                serde_json::Value::Object(object).to_string()
            }
            // 前端不在也不影响连线本身：只回执行结果。
            _ => serde_json::json!({ "ok": true, field: result, "note": summary }).to_string(),
        }
    }
}

#[tool_router(router = canvas_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 读工作台画布：画布标签列表、当前画布、卡片（taskId/标题/状态/工作空间/项目/坐标/所在区域框）、
    /// 手动区域框、自动整理开关，以及卡片之间的连线 links（至少一端在这张画布上）：
    /// `{id, from:{id,title}, to:{id,title}, kind, createdBy}`。kind：flow 流程（from 完成后做 to，有向）|
    /// parent 父子（from 是 to 的父任务）| related 关联（无向）| follows 接续（to 是从 from 拆出来的，只读）。
    /// createdBy：user / mcp；父子与接续由任务关系推导，为 system。连线只是标注，不会自动启动任务。
    /// sheetId 不传 = 当前画布。改画布 / 连线用 canvas_edit。
    #[tool]
    pub(crate) async fn canvas_get(
        &self,
        Parameters(params): Parameters<McpCanvasGetParams>,
    ) -> String {
        debug!(sheet = ?params.sheet_id, "mcp::canvas_get");
        let sheet = params
            .sheet_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let reply = send_canvas_command(
            self.state.ui.as_ref(),
            serde_json::json!({ "op": "get", "sheetId": sheet }),
        )
        .await;
        with_links(&self.state, reply).await
    }

    /// 改工作台画布（op 见参数说明）：切换 / 新建画布、增删卡片、挪卡、整理、自动整理开关、
    /// 建区域框分组、绑定 / 解绑、聚焦某张卡、连线 / 删线（link / unlink）。
    /// 返回执行后的画布摘要（同 canvas_get）。先 canvas_get 拿 id。
    #[tool]
    pub(crate) async fn canvas_edit(
        &self,
        Parameters(params): Parameters<McpCanvasEditParams>,
    ) -> String {
        debug!(op = %params.op, "mcp::canvas_edit");
        if LINK_OPS.contains(&params.op.trim()) {
            return self.canvas_link_edit(&params).await;
        }
        match build_canvas_edit_command(&params) {
            Ok(command) => {
                let reply = send_canvas_command(self.state.ui.as_ref(), command).await;
                with_links(&self.state, reply).await
            }
            Err(error) => error,
        }
    }
}

#[cfg(test)]
#[path = "canvas_tests.rs"]
mod tests;
