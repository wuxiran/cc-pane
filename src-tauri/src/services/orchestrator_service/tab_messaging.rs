//! 按 tabId 寻址的跨面板消息（`message_tab`）与 `list_sessions` 的面板定位字段。
//!
//! # 为什么按 tabId 寻址
//!
//! Claude Code 自己的跨会话对端名每次进程重启 / CC-Panes 恢复标签都会变，PTY
//! sessionId 也会随恢复换新；唯一跨重启稳定的是 CC-Panes 的标签 id。本模块把
//! tabId 现场解析成**当前**的 PTY 会话，再交给 send_to_worker 同一条「忙时排队、
//! 空闲补投」引擎（`dispatch_directive`）投递。
//!
//! # 解析顺序
//!
//! 1. 前端面板树（`orchestrator-query-panes`，权威）：按 leaf 解析活会话——含
//!    「非当前布局、savedSessionId 在后台活着但未 attach」的 detached 会话；
//! 2. 前端不响应时退到后端会话档案（provenance 的 `origin_tab_id`）：同一 tab
//!    名下仍存活、创建时间最新的会话。恢复时新建的会话同样带 originTabId，所以
//!    这条兜底也能跟到恢复后的新会话。
use super::*;
use cc_panes_core::models::TerminalSessionProvenance;
use cc_panes_core::services::TerminalAdoptionSnapshot;

/// 前端面板查询事件（list_panes 同源）。
pub(super) const PANES_QUERY_EVENT: &str = "orchestrator-query-panes";
/// message_tab / list_panes 等前端回包的超时。
pub(super) const PANES_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// list_sessions 只拿面板信息做补充字段，前端不响应时不该把它拖太久。
const SESSION_ENRICH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpMessageTabParams {
    /// 目标标签 ID（list_panes 的 tabs[].id；跨重启 / 会话恢复保持不变；用户按 F1 复制的 CCP ID 即此值）
    pub(super) tab_id: String,
    /// 消息正文；投递时自动加 `[来自 <发送方>]` 来源头
    pub(super) message: String,
    /// true（默认）时粘贴后回车提交；false 时仅放入输入框
    pub(super) submit: Option<bool>,
}

// ============ 前端面板快照解析 ============

/// 面板快照里一条 tab（只取寻址所需字段，全部可缺失以兼容旧前端）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct PaneTabEntry {
    pub(super) id: String,
    pub(super) title: Option<String>,
    pub(super) content_type: Option<String>,
    pub(super) project_path: Option<String>,
    pub(super) session_id: Option<String>,
    pub(super) session_state: Option<String>,
    pub(super) cli_tool: Option<String>,
    pub(super) launch_id: Option<String>,
    pub(super) terminal_session_ids: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PaneView {
    pane_id: String,
    tabs: Vec<PaneTabEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LayoutView {
    id: String,
    name: Option<String>,
    panes: Vec<PaneView>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct PanesPayload {
    layouts: Vec<LayoutView>,
}

/// tab 及其所在布局 / 面板。
#[derive(Debug, Clone)]
pub(super) struct TabLocation {
    pub(super) tab: PaneTabEntry,
    pub(super) layout_id: String,
    pub(super) layout_name: Option<String>,
    pub(super) pane_id: String,
}

impl TabLocation {
    /// 该 tab 名下的全部会话（活跃 leaf 优先，其次分屏里的其余 leaf）。
    fn session_ids(&self) -> impl Iterator<Item = &str> {
        self.tab
            .session_id
            .iter()
            .chain(self.tab.terminal_session_ids.iter())
            .map(String::as_str)
    }
}

pub(super) fn parse_tab_locations(json: &str) -> std::result::Result<Vec<TabLocation>, String> {
    let payload: PanesPayload =
        serde_json::from_str(json).map_err(|error| format!("解析面板快照失败: {error}"))?;
    let mut locations = Vec::new();
    for layout in payload.layouts {
        for pane in layout.panes {
            for tab in pane.tabs {
                locations.push(TabLocation {
                    tab,
                    layout_id: layout.id.clone(),
                    layout_name: layout.name.clone(),
                    pane_id: pane.pane_id.clone(),
                });
            }
        }
    }
    Ok(locations)
}

/// 向前端发查询事件并等回包（list_panes / list_open_files 同款 pending-query 协议）。
/// 错误串保持旧 list_panes 的原文，调用方可直接返回给 MCP。
pub(super) async fn query_frontend(
    state: &AppState,
    event_name: &str,
    timeout: std::time::Duration,
) -> std::result::Result<String, String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    state
        .pending_queries
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(request_id.clone(), tx);
    let event = OrchestratorQueryEvent {
        request_id: request_id.clone(),
    };
    let _ = state.app_handle.emit(event_name, &event);
    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(data)) => Ok(data),
        Ok(Err(_)) => Err("错误: 前端响应通道已关闭".to_string()),
        Err(_) => {
            state
                .pending_queries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&request_id);
            Err(format!(
                "错误: 查询超时（{}秒），前端未响应",
                timeout.as_secs()
            ))
        }
    }
}

async fn query_tab_locations(
    state: &AppState,
    timeout: std::time::Duration,
) -> Option<Vec<TabLocation>> {
    let json = match query_frontend(state, PANES_QUERY_EVENT, timeout).await {
        Ok(json) => json,
        Err(error) => {
            warn!(error = %error, "tab-messaging: 前端面板查询失败");
            return None;
        }
    };
    match parse_tab_locations(&json) {
        Ok(locations) => Some(locations),
        Err(error) => {
            warn!(error = %error, "tab-messaging: 面板快照无法解析");
            None
        }
    }
}

// ============ tabId → 会话解析 ============

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum TabResolvedVia {
    /// 前端面板树（权威）
    Layout,
    /// 前端未响应，按后端会话档案的 origin_tab_id 兜底
    Provenance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TabSessionTarget {
    pub(super) tab_id: String,
    pub(super) session_id: String,
    pub(super) title: Option<String>,
    pub(super) layout_name: Option<String>,
    pub(super) project_path: Option<String>,
    pub(super) via: TabResolvedVia,
}

pub(super) fn resolve_tab_target_from_layout(
    locations: &[TabLocation],
    tab_id: &str,
) -> std::result::Result<TabSessionTarget, String> {
    let matches: Vec<&TabLocation> = locations
        .iter()
        .filter(|location| location.tab.id == tab_id)
        .collect();
    let Some(first) = matches.first() else {
        return Err(format!(
            "tab '{tab_id}' 不存在（用 list_panes 查看可用的 tabs[].id）"
        ));
    };
    let content_type = first.tab.content_type.as_deref().unwrap_or("terminal");
    if content_type != "terminal" {
        return Err(format!(
            "tab '{tab_id}' 不是终端标签（contentType={content_type}），无法投递消息"
        ));
    }
    let mut session_ids: Vec<&str> = matches
        .iter()
        .filter_map(|location| location.tab.session_id.as_deref())
        .collect();
    session_ids.sort_unstable();
    session_ids.dedup();
    match session_ids.as_slice() {
        [] => Err(format!(
            "tab '{tab_id}' 当前没有活会话（sessionState={}），先切到该标签让它恢复或重新启动",
            first.tab.session_state.as_deref().unwrap_or("unknown")
        )),
        [session_id] => Ok(TabSessionTarget {
            tab_id: tab_id.to_string(),
            session_id: (*session_id).to_string(),
            title: first.tab.title.clone(),
            layout_name: first.layout_name.clone(),
            project_path: first.tab.project_path.clone(),
            via: TabResolvedVia::Layout,
        }),
        _ => Err(format!(
            "tab '{tab_id}' 在多个布局中指向不同会话（{}），无法确定投递目标",
            session_ids.join(", ")
        )),
    }
}

fn is_live_status(status: SessionStatus) -> bool {
    !matches!(status, SessionStatus::Exited | SessionStatus::Error)
}

pub(super) fn resolve_tab_target_from_provenance(
    snapshot: &TerminalAdoptionSnapshot,
    tab_id: &str,
) -> std::result::Result<TabSessionTarget, String> {
    let live: HashSet<&str> = snapshot
        .sessions
        .iter()
        .filter(|session| is_live_status(session.status))
        .map(|session| session.session_id.as_str())
        .collect();
    snapshot
        .provenance
        .values()
        .filter(|provenance| provenance.origin_tab_id.as_deref() == Some(tab_id))
        .filter(|provenance| live.contains(provenance.session_id.as_str()))
        .max_by_key(|provenance| provenance.created_at_ms)
        .map(|provenance| TabSessionTarget {
            tab_id: tab_id.to_string(),
            session_id: provenance.session_id.clone(),
            title: None,
            layout_name: None,
            project_path: Some(provenance.project_path.clone()),
            via: TabResolvedVia::Provenance,
        })
        .ok_or_else(|| format!("前端未响应，且后端会话档案里找不到 tab '{tab_id}' 名下的活会话"))
}

// ============ 消息构造 ============

/// 来源头里的发送方：优先「标签标题 · tabId」（收件方可直接 message_tab 回信），
/// 其次 launchId，都拿不到时给一个泛称。
pub(super) fn sender_label(
    locations: Option<&[TabLocation]>,
    caller_launch_id: Option<&str>,
    caller_session_id: Option<&str>,
) -> String {
    let caller_tab = locations.and_then(|locations| {
        locations.iter().find(|location| {
            let by_launch = caller_launch_id
                .is_some_and(|launch_id| location.tab.launch_id.as_deref() == Some(launch_id));
            let by_session = caller_session_id
                .is_some_and(|session_id| location.session_ids().any(|id| id == session_id));
            by_launch || by_session
        })
    });
    if let Some(location) = caller_tab {
        let title = location
            .tab
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or("未命名标签");
        return format!("{title} · tabId={}", location.tab.id);
    }
    match caller_launch_id {
        Some(launch_id) => format!("launchId={launch_id}"),
        None => "MCP 调用方".to_string(),
    }
}

/// 与 `[leader-directive] …` 同形：来源头和正文同一行开头，纯 shell 目标也不会把
/// 来源头当成一条独立命令执行。
pub(super) fn compose_tab_message(sender: &str, body: &str) -> String {
    format!("[来自 {sender}] {body}")
}

pub(super) fn build_tab_message_directive(
    target: &TabSessionTarget,
    text: String,
    submit: bool,
) -> PendingDirective {
    PendingDirective {
        id: uuid::Uuid::new_v4().to_string(),
        kind: DirectiveKind::TabMessage,
        leader_binding_id: String::new(),
        worker_binding_id: String::new(),
        worker_session_id: target.session_id.clone(),
        workspace_id: pipe_workspace_id(None, target.project_path.as_deref()),
        message: text,
        submit,
        attempt: 0,
        queued_at: std::time::Instant::now(),
    }
}

// ============ message_tab 主流程 ============

async fn resolve_tab_target(
    state: &AppState,
    locations: Option<&[TabLocation]>,
    tab_id: &str,
) -> std::result::Result<TabSessionTarget, String> {
    if let Some(locations) = locations {
        return resolve_tab_target_from_layout(locations, tab_id);
    }
    let snapshot = backend_call(state, |backend| backend.adoption_snapshot())
        .await
        .map_err(|error| format!("前端未响应，且读取后端会话档案失败: {error}"))?;
    resolve_tab_target_from_provenance(&snapshot, tab_id)
}

async fn caller_session_id(state: &AppState, launch_id: Option<&str>) -> Option<String> {
    let launch_id = launch_id?.to_string();
    backend_call(state, move |backend| {
        backend.find_session_id_by_launch_id(&launch_id)
    })
    .await
    .ok()
    .flatten()
}

pub(super) async fn message_tab(
    state: &AppState,
    params: McpMessageTabParams,
    extensions: &Extensions,
) -> String {
    let tab_id = params.tab_id.trim();
    if tab_id.is_empty() {
        return "错误: tabId 不能为空".to_string();
    }
    if params.message.trim().is_empty() {
        return "错误: message 不能为空".to_string();
    }
    let locations = query_tab_locations(state, PANES_QUERY_TIMEOUT).await;
    let target = match resolve_tab_target(state, locations.as_deref(), tab_id).await {
        Ok(target) => target,
        Err(error) => return format!("错误: {error}"),
    };
    let runtime = DirectiveRuntime::from_app_state(state);
    match query_directive_session_status(&runtime, &target.session_id).await {
        Ok(Some(status)) if is_live_status(status) => {}
        Ok(Some(status)) => {
            return format!(
                "错误: tab '{tab_id}' 的会话 {} 已不可用（status={status:?}）",
                target.session_id
            )
        }
        Ok(None) => {
            return format!(
                "错误: tab '{tab_id}' 解析到的会话 {} 在后端不存在",
                target.session_id
            )
        }
        Err(error) => return format!("错误: 读取会话状态失败: {error}"),
    }

    let caller_launch_id = caller_launch_id_from_extensions(extensions);
    let caller_session = caller_session_id(state, caller_launch_id.as_deref()).await;
    if caller_session.as_deref() == Some(target.session_id.as_str()) {
        return format!("错误: tab '{tab_id}' 就是调用方自己的会话，不能给自己发消息");
    }
    let sender = sender_label(
        locations.as_deref(),
        caller_launch_id.as_deref(),
        caller_session.as_deref(),
    );
    let fallback_dir = state.app_paths.data_dir().to_string_lossy().to_string();
    let body = externalize_long_prompt(
        target.project_path.as_deref().unwrap_or(&fallback_dir),
        &uuid::Uuid::new_v4().to_string(),
        params.message,
    );
    let directive = build_tab_message_directive(
        &target,
        compose_tab_message(&sender, &body),
        params.submit.unwrap_or(true),
    );
    info!(
        tab_id,
        session_id = %target.session_id,
        via = ?target.via,
        "mcp::message_tab dispatch"
    );
    let delivery =
        match dispatch_directive(runtime, directive, DirectiveDeliverySource::Initial).await {
            DirectiveAttempt::Delivered => "delivered",
            DirectiveAttempt::Queued => "queued",
            DirectiveAttempt::Failed(reason) => {
                return format!("错误: 投递到 tab '{tab_id}' 失败: {reason}")
            }
        };
    let mut result = serde_json::json!({
        "success": true,
        "tabId": tab_id,
        "sessionId": target.session_id,
        "delivery": delivery,
        "resolvedVia": target.via,
    });
    insert_opt(&mut result, "tabTitle", target.title.as_deref());
    insert_opt(&mut result, "layoutName", target.layout_name.as_deref());
    result.to_string()
}

// ============ list_sessions 面板定位字段 ============

fn insert_opt(value: &mut serde_json::Value, key: &str, field: Option<&str>) {
    if let Some(field) = field.filter(|field| !field.is_empty()) {
        value[key] = serde_json::Value::String(field.to_string());
    }
}

/// 给一条会话 JSON 补上定位字段；拿不到的字段省略。
/// 面板树里找不到（标签已关 / 前端未响应）时只给后端档案里的 `originTabId`——
/// 它是会话出生时的标签，未必仍存在，故不冒充 `tabId`。
pub(super) fn enrich_session_json(
    value: &mut serde_json::Value,
    location: Option<&TabLocation>,
    provenance: Option<&TerminalSessionProvenance>,
) {
    if let Some(location) = location {
        insert_opt(value, "tabId", Some(&location.tab.id));
        insert_opt(value, "tabTitle", location.tab.title.as_deref());
        insert_opt(value, "layoutId", Some(&location.layout_id));
        insert_opt(value, "layoutName", location.layout_name.as_deref());
        insert_opt(value, "paneId", Some(&location.pane_id));
        insert_opt(value, "projectPath", location.tab.project_path.as_deref());
        insert_opt(value, "cliTool", location.tab.cli_tool.as_deref());
    }
    if let Some(provenance) = provenance {
        if value.get("tabId").is_none() {
            insert_opt(value, "originTabId", provenance.origin_tab_id.as_deref());
        }
        if value.get("projectPath").is_none() {
            insert_opt(value, "projectPath", Some(&provenance.project_path));
        }
        if value.get("cliTool").is_none() {
            insert_opt(value, "cliTool", Some(&provenance.cli_tool));
        }
    }
}

/// sessionId → 所在 tab（含分屏里的非活跃 leaf 与 detached 会话）。
pub(super) fn index_locations_by_session(locations: &[TabLocation]) -> HashMap<&str, &TabLocation> {
    let mut index = HashMap::new();
    for location in locations {
        for session_id in location.session_ids() {
            index.entry(session_id).or_insert(location);
        }
    }
    index
}

pub(super) async fn list_sessions_json(state: &AppState) -> String {
    let statuses = match query_all_session_statuses_detailed(state).await {
        Ok(statuses) => statuses,
        Err(error) => return format!("错误: 获取会话列表失败: {}", error),
    };
    let (locations, snapshot) = tokio::join!(
        query_tab_locations(state, SESSION_ENRICH_TIMEOUT),
        backend_call(state, |backend| backend.adoption_snapshot()),
    );
    let locations = locations.unwrap_or_default();
    let index = index_locations_by_session(&locations);
    let provenance = snapshot
        .map(|snapshot| snapshot.provenance)
        .unwrap_or_default();
    let sessions: Vec<serde_json::Value> = statuses
        .iter()
        .map(|status| {
            let mut value = session_status_json(status);
            let session_id = status.info.session_id.as_str();
            enrich_session_json(
                &mut value,
                index.get(session_id).copied(),
                provenance.get(session_id),
            );
            value
        })
        .collect();
    serde_json::json!({ "sessions": sessions }).to_string()
}
