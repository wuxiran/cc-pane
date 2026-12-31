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
//! 2. 前端不响应、或 tab 在面板树里却没有活会话时，退到后端会话档案（provenance
//!    的 `origin_tab_id`）：同一 tab 名下仍存活的会话（同一 leaf 只取最新）。恢复时
//!    新建的会话同样带 originTabId，所以这条兜底也能跟到恢复后的新会话。
//!
//! 活性一律以后端会话状态（adoption snapshot）为准，前端给的 sessionId 只是候选。
//! 分屏 tab 里可能同时有 agent 与纯 shell：只投给 agent leaf（纯 shell 会把消息
//! 当命令执行），全是 shell 时拒绝，多个 agent 时报歧义。
use super::*;
use cc_panes_core::models::TerminalSessionProvenance;
use cc_panes_core::services::TerminalAdoptionSnapshot;

/// 前端面板查询事件（list_panes 同源）。
pub const PANES_QUERY_EVENT: &str = events::QUERY_PANES;
/// message_tab / list_panes 等前端回包的超时。
pub const PANES_QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// list_sessions 只拿面板信息做补充字段，前端不响应时不该把它拖太久。
const SESSION_ENRICH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpMessageTabParams {
    /// 目标标签 ID（list_panes 的 tabs[].id；跨重启 / 会话恢复保持不变；用户按 F1 复制的 CCP ID 即此值）
    pub tab_id: String,
    /// 消息正文；投递时自动加 `[来自 <发送方>]` 来源头
    pub message: String,
    /// true（默认）时粘贴后回车提交；false 时仅放入输入框
    pub submit: Option<bool>,
}

// ============ 前端面板快照解析 ============

/// 面板快照里一条 tab（只取寻址所需字段，全部可缺失以兼容旧前端）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PaneTabEntry {
    pub id: String,
    pub title: Option<String>,
    pub content_type: Option<String>,
    pub project_path: Option<String>,
    pub session_id: Option<String>,
    pub session_state: Option<String>,
    pub cli_tool: Option<String>,
    pub launch_id: Option<String>,
    pub saved_session_id: Option<String>,
    pub terminal_session_ids: Vec<String>,
    /// 分屏里每个 leaf（新前端才有；旧前端只给 terminalSessionIds）
    pub terminal_leaves: Vec<PaneLeafEntry>,
}

/// 终端分屏里的一个 leaf。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PaneLeafEntry {
    pub session_id: Option<String>,
    pub saved_session_id: Option<String>,
    /// 前端对纯 shell leaf 报 `"none"`
    pub cli_tool: Option<String>,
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
pub struct TabLocation {
    pub tab: PaneTabEntry,
    pub layout_id: String,
    pub layout_name: Option<String>,
    pub pane_id: String,
}

impl TabLocation {
    /// 该 tab 名下的全部会话（活跃 leaf 优先，其次分屏里的其余 leaf）。
    fn session_ids(&self) -> impl Iterator<Item = &str> {
        let leaves = self
            .tab
            .terminal_leaves
            .iter()
            .flat_map(|leaf| leaf.session_id.iter().chain(leaf.saved_session_id.iter()));
        self.tab
            .session_id
            .iter()
            .chain(self.tab.saved_session_id.iter())
            .chain(self.tab.terminal_session_ids.iter())
            .chain(leaves)
            .map(String::as_str)
    }
}

pub fn parse_tab_locations(json: &str) -> std::result::Result<Vec<TabLocation>, String> {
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
pub async fn query_frontend(
    ui: &dyn ports::OrchestratorUi,
    event_name: &str,
    timeout: std::time::Duration,
) -> std::result::Result<String, String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = OrchestratorQueryEvent {
        request_id: request_id.clone(),
    };
    let query = ports::FrontendQuery {
        event: event_name,
        target: None,
        request_id,
        timeout,
        on_emit_error: ports::OnEmitError::KeepWaiting,
    };
    match ui.query_frontend(query, &event).await {
        Ok(data) => Ok(data),
        Err(ports::FrontendQueryError::Timeout) => Err(format!(
            "错误: 查询超时（{}秒），前端未响应",
            timeout.as_secs()
        )),
        Err(_) => Err("错误: 前端响应通道已关闭".to_string()),
    }
}

async fn query_tab_locations(
    ui: &dyn ports::OrchestratorUi,
    timeout: std::time::Duration,
) -> Option<Vec<TabLocation>> {
    let json = match query_frontend(ui, PANES_QUERY_EVENT, timeout).await {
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

/// list_sessions / 派发方标签解析：面板只做补充，按 [`SESSION_ENRICH_TIMEOUT`]（2 秒）放弃。
pub async fn query_tab_locations_for_enrich(
    ui: &dyn ports::OrchestratorUi,
) -> Option<Vec<TabLocation>> {
    query_tab_locations(ui, SESSION_ENRICH_TIMEOUT).await
}

// ============ tabId → 会话解析 ============

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TabResolvedVia {
    /// 前端面板树（权威）
    Layout,
    /// 前端未响应，按后端会话档案的 origin_tab_id 兜底
    Provenance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSessionTarget {
    pub tab_id: String,
    pub session_id: String,
    pub title: Option<String>,
    pub layout_name: Option<String>,
    pub project_path: Option<String>,
    pub via: TabResolvedVia,
}

fn is_live_status(status: SessionStatus) -> bool {
    !matches!(status, SessionStatus::Exited | SessionStatus::Error)
}

/// 后端是否认为该会话活着；拿不到后端快照时不做过滤（后续投递前仍会查状态）。
fn backend_live(snapshot: Option<&TerminalAdoptionSnapshot>, session_id: &str) -> bool {
    snapshot.is_none_or(|snapshot| {
        snapshot
            .sessions
            .iter()
            .any(|session| session.session_id == session_id && is_live_status(session.status))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliClass {
    Agent,
    Shell,
    Unknown,
}

fn classify_cli(cli_tool: Option<&str>) -> CliClass {
    match cli_tool.map(str::trim) {
        None => CliClass::Unknown,
        Some("" | "none" | "shell" | "terminal") => CliClass::Shell,
        Some(_) => CliClass::Agent,
    }
}

/// 一个可投递的会话候选（每个 leaf 至多一个）。
#[derive(Debug, Clone)]
struct SessionCandidate {
    session_id: String,
    cli_tool: Option<String>,
}

fn first_live<'a>(
    snapshot: Option<&TerminalAdoptionSnapshot>,
    ids: impl IntoIterator<Item = &'a Option<String>>,
) -> Option<String> {
    ids.into_iter()
        .flatten()
        .find(|id| !id.is_empty() && backend_live(snapshot, id))
        .cloned()
}

fn push_candidate(candidates: &mut Vec<SessionCandidate>, candidate: SessionCandidate) {
    if !candidates
        .iter()
        .any(|existing| existing.session_id == candidate.session_id)
    {
        candidates.push(candidate);
    }
}

fn layout_candidates(
    matches: &[&TabLocation],
    snapshot: Option<&TerminalAdoptionSnapshot>,
) -> Vec<SessionCandidate> {
    let mut candidates = Vec::new();
    for location in matches {
        let tab = &location.tab;
        if !tab.terminal_leaves.is_empty() {
            for leaf in &tab.terminal_leaves {
                if let Some(session_id) =
                    first_live(snapshot, [&leaf.session_id, &leaf.saved_session_id])
                {
                    let cli_tool = leaf.cli_tool.clone();
                    push_candidate(
                        &mut candidates,
                        SessionCandidate {
                            session_id,
                            cli_tool,
                        },
                    );
                }
            }
            continue;
        }
        // 旧前端：只有活跃 leaf 带 cliTool，其余 leaf 的类别靠后端档案补
        let active = first_live(snapshot, [&tab.session_id, &tab.saved_session_id]);
        if let Some(session_id) = active.clone() {
            let cli_tool = tab.cli_tool.clone();
            push_candidate(
                &mut candidates,
                SessionCandidate {
                    session_id,
                    cli_tool,
                },
            );
        }
        for session_id in &tab.terminal_session_ids {
            if Some(session_id) != active.as_ref() && backend_live(snapshot, session_id) {
                let session_id = session_id.clone();
                push_candidate(
                    &mut candidates,
                    SessionCandidate {
                        session_id,
                        cli_tool: None,
                    },
                );
            }
        }
    }
    candidates
}

/// 后端档案里 `origin_tab_id == tab_id` 的活会话；同一 leaf（origin_terminal_pane_id）
/// 只留创建最晚的那条——恢复会给同一 leaf 换新会话。
fn provenance_candidates(
    snapshot: &TerminalAdoptionSnapshot,
    tab_id: &str,
) -> Vec<SessionCandidate> {
    let mut newest: HashMap<&str, &TerminalSessionProvenance> = HashMap::new();
    for provenance in snapshot.provenance.values() {
        if provenance.origin_tab_id.as_deref() != Some(tab_id)
            || !backend_live(Some(snapshot), &provenance.session_id)
        {
            continue;
        }
        let key = provenance
            .origin_terminal_pane_id
            .as_deref()
            .unwrap_or(provenance.session_id.as_str());
        let keep = newest
            .get(key)
            .is_none_or(|current| current.created_at_ms < provenance.created_at_ms);
        if keep {
            newest.insert(key, provenance);
        }
    }
    let mut picked: Vec<&TerminalSessionProvenance> = newest.into_values().collect();
    picked.sort_by_key(|a| std::cmp::Reverse(a.created_at_ms));
    picked
        .into_iter()
        .map(|provenance| SessionCandidate {
            session_id: provenance.session_id.clone(),
            cli_tool: Some(provenance.cli_tool.clone()),
        })
        .collect()
}

/// 在候选里挑唯一的 agent 会话：前端没报 cliTool 时用后端档案补；
/// 全是纯 shell 时拒绝；多个 agent（或多个类别未知）时报歧义并列出会话。
fn choose_agent_session(
    tab_id: &str,
    candidates: &[SessionCandidate],
    snapshot: Option<&TerminalAdoptionSnapshot>,
) -> std::result::Result<String, String> {
    let classified: Vec<(&str, CliClass)> = candidates
        .iter()
        .map(|candidate| {
            let cli_tool = candidate.cli_tool.as_deref().or_else(|| {
                snapshot
                    .and_then(|snapshot| snapshot.provenance.get(&candidate.session_id))
                    .map(|provenance| provenance.cli_tool.as_str())
            });
            (candidate.session_id.as_str(), classify_cli(cli_tool))
        })
        .collect();
    let of_class = |class: CliClass| -> Vec<&str> {
        classified
            .iter()
            .filter(|(_, item)| *item == class)
            .map(|(id, _)| *id)
            .collect()
    };
    let agents = of_class(CliClass::Agent);
    let pool = if agents.is_empty() {
        of_class(CliClass::Unknown)
    } else {
        agents
    };
    match pool.as_slice() {
        [session_id] => Ok((*session_id).to_string()),
        [] => Err(format!(
            "tab '{tab_id}' 只有纯 shell 终端（terminalSessionIds: {}），没有 agent CLI；为免把消息当命令执行，拒绝投递",
            of_class(CliClass::Shell).join(", ")
        )),
        many => Err(format!(
            "tab '{tab_id}' 有多个 agent 会话（terminalSessionIds: {}），无法确定投递目标；可改用 submit_to_session 指定 sessionId",
            many.join(", ")
        )),
    }
}

/// tabId → 当前投递目标。`locations` 为 None 表示前端未响应；`snapshot` 为 None
/// 表示读后端档案失败（此时不做活性过滤，投递前另有状态检查兜底）。
pub fn resolve_tab_target(
    locations: Option<&[TabLocation]>,
    snapshot: Option<&TerminalAdoptionSnapshot>,
    tab_id: &str,
) -> std::result::Result<TabSessionTarget, String> {
    let Some(locations) = locations else {
        let snapshot = snapshot.ok_or_else(|| "前端未响应，且读取后端会话档案失败".to_string())?;
        return resolve_tab_target_from_provenance(snapshot, tab_id);
    };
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
    let target =
        |session_id: String, via: TabResolvedVia, fallback_path: Option<&str>| TabSessionTarget {
            tab_id: tab_id.to_string(),
            session_id,
            title: first.tab.title.clone(),
            layout_name: first.layout_name.clone(),
            project_path: first
                .tab
                .project_path
                .clone()
                .or_else(|| fallback_path.map(str::to_string)),
            via,
        };
    let candidates = layout_candidates(&matches, snapshot);
    if !candidates.is_empty() {
        let session_id = choose_agent_session(tab_id, &candidates, snapshot)?;
        return Ok(target(session_id, TabResolvedVia::Layout, None));
    }
    // tab 在面板树里但前端没报活会话（如 savedSessionId 未回传 / 状态表滞后）：
    // 以后端会话档案为准再找一次。
    if let Some(snapshot) = snapshot {
        let candidates = provenance_candidates(snapshot, tab_id);
        if !candidates.is_empty() {
            let session_id = choose_agent_session(tab_id, &candidates, Some(snapshot))?;
            let path = snapshot
                .provenance
                .get(&session_id)
                .map(|provenance| provenance.project_path.clone());
            return Ok(target(
                session_id,
                TabResolvedVia::Provenance,
                path.as_deref(),
            ));
        }
    }
    Err(format!(
        "tab '{tab_id}' 当前没有活会话（sessionState={}），先切到该标签让它恢复或重新启动",
        first.tab.session_state.as_deref().unwrap_or("unknown")
    ))
}

pub fn resolve_tab_target_from_provenance(
    snapshot: &TerminalAdoptionSnapshot,
    tab_id: &str,
) -> std::result::Result<TabSessionTarget, String> {
    let candidates = provenance_candidates(snapshot, tab_id);
    if candidates.is_empty() {
        return Err(format!(
            "前端未响应，且后端会话档案里找不到 tab '{tab_id}' 名下的活会话"
        ));
    }
    let session_id = choose_agent_session(tab_id, &candidates, Some(snapshot))?;
    let project_path = snapshot
        .provenance
        .get(&session_id)
        .map(|provenance| provenance.project_path.clone());
    Ok(TabSessionTarget {
        tab_id: tab_id.to_string(),
        session_id,
        title: None,
        layout_name: None,
        project_path,
        via: TabResolvedVia::Provenance,
    })
}

// ============ 消息构造 ============

/// 来源头标题的最大字符数。
const SENDER_TITLE_MAX_CHARS: usize = 40;

/// 正文里会被收件方当成「系统来源头」的行首标记：行首出现时前置 `\` 转义，
/// 防止正文伪造一条 `[来自 …]` / `[leader-directive]` 消息。
const FORGEABLE_LINE_PREFIXES: [&str; 3] = ["[来自 ", "[leader-directive]", "[CC-Panes 通知]"];

/// 正文清洗：剔除 ESC / CR 等控制字符（只保留 `\n` `\t`），行首伪来源头加 `\` 转义。
pub fn sanitize_message_body(body: &str) -> String {
    let stripped: String = body
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    stripped
        .split('\n')
        .map(|line| {
            let rest = line.trim_start();
            if FORGEABLE_LINE_PREFIXES
                .iter()
                .any(|prefix| rest.starts_with(prefix))
            {
                let indent = &line[..line.len() - rest.len()];
                format!("{indent}\\{rest}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 来源头字段清洗：去掉 `]`、换行与其余控制字符，可选截断。
fn sanitize_header_field(value: &str, max_chars: Option<usize>) -> String {
    let cleaned: String = value
        .chars()
        .filter(|c| *c != ']' && !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    match max_chars {
        Some(max) => trimmed.chars().take(max).collect(),
        None => trimmed.to_string(),
    }
}

pub fn sanitize_sender_title(title: &str) -> String {
    sanitize_header_field(title, Some(SENDER_TITLE_MAX_CHARS))
}

/// 调用方所在的 tab（按 launchId 或会话匹配）。
pub fn caller_tab_location<'a>(
    locations: Option<&'a [TabLocation]>,
    caller_launch_id: Option<&str>,
    caller_session_id: Option<&str>,
) -> Option<&'a TabLocation> {
    locations?.iter().find(|location| {
        let by_launch = caller_launch_id
            .is_some_and(|launch_id| location.tab.launch_id.as_deref() == Some(launch_id));
        let by_session = caller_session_id
            .is_some_and(|session_id| location.session_ids().any(|id| id == session_id));
        by_launch || by_session
    })
}

/// 来源头里的发送方：优先「标签标题 · tabId」（收件方可直接 message_tab 回信），
/// 其次 launchId，都拿不到时给一个泛称。
pub fn sender_label(
    locations: Option<&[TabLocation]>,
    caller_launch_id: Option<&str>,
    caller_session_id: Option<&str>,
) -> String {
    if let Some(location) = caller_tab_location(locations, caller_launch_id, caller_session_id) {
        let title = location
            .tab
            .title
            .as_deref()
            .map(sanitize_sender_title)
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| "未命名标签".to_string());
        return format!(
            "{title} · tabId={}",
            sanitize_header_field(&location.tab.id, None)
        );
    }
    match caller_launch_id {
        Some(launch_id) => format!("launchId={}", sanitize_header_field(launch_id, None)),
        None => "MCP 调用方".to_string(),
    }
}

/// 访客调用方（远程电脑上的会话，见 `crate::guest_tokens`）的来源头：本机面板树里找得到
/// 它的标签时仍按 [`sender_label`]，否则显示「<授权名> (remote) · launchId=…」。
pub fn caller_sender_label(
    locations: Option<&[TabLocation]>,
    caller_launch_id: Option<&str>,
    caller_session_id: Option<&str>,
    guest: Option<&crate::remote_access::GuestCaller>,
) -> String {
    match guest {
        Some(guest)
            if caller_tab_location(locations, caller_launch_id, caller_session_id).is_none() =>
        {
            let label = sanitize_sender_title(&guest.label);
            let label = if label.is_empty() {
                sanitize_sender_title(&guest.device_id)
            } else {
                label
            };
            format!(
                "{label} (remote) · launchId={}",
                sanitize_header_field(&guest.launch_id, None)
            )
        }
        _ => sender_label(locations, caller_launch_id, caller_session_id),
    }
}

/// 与 `[leader-directive] …` 同形：来源头和正文同一行开头，纯 shell 目标也不会把
/// 来源头当成一条独立命令执行。正文须先经 [`sanitize_message_body`]。
pub fn compose_tab_message(sender: &str, body: &str) -> String {
    format!("[来自 {sender}] {body}")
}

pub fn build_tab_message_directive(
    target: &TabSessionTarget,
    text: String,
    submit: bool,
    route: TabMessageRoute,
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
        tab_route: Some(route),
    }
}

// ============ message_tab 主流程 ============

async fn caller_session_id(state: &AppState, launch_id: Option<&str>) -> Option<String> {
    let launch_id = launch_id?.to_string();
    backend_call(state, move |backend| {
        backend.find_session_id_by_launch_id(&launch_id)
    })
    .await
    .ok()
    .flatten()
}

/// 发送方 tab：面板树里找调用方；前端未响应时用调用方会话档案的 originTabId。
fn caller_tab_id(
    locations: Option<&[TabLocation]>,
    snapshot: Option<&TerminalAdoptionSnapshot>,
    caller_launch_id: Option<&str>,
    caller_session_id: Option<&str>,
) -> Option<String> {
    caller_tab_location(locations, caller_launch_id, caller_session_id)
        .map(|location| location.tab.id.clone())
        .or_else(|| {
            let session_id = caller_session_id?;
            snapshot?.provenance.get(session_id)?.origin_tab_id.clone()
        })
}

/// 派发方的稳定 tabId：先按派发方会话（显式 parentSessionId 优先于调用方自身）找，
/// 再按 launchId 找；面板树找不到时用会话档案的 originTabId。
pub fn dispatcher_tab_id(
    locations: Option<&[TabLocation]>,
    snapshot: Option<&TerminalAdoptionSnapshot>,
    caller_launch_id: Option<&str>,
    dispatcher_session_id: Option<&str>,
) -> Option<String> {
    caller_tab_id(locations, snapshot, None, dispatcher_session_id)
        .or_else(|| caller_tab_id(locations, snapshot, caller_launch_id, None))
}

/// 派发方所在的桌面标签（写进信封的 parentTabId / parentTitle）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatcherTab {
    pub tab_id: String,
    /// 标签标题（面板树里拿得到时）。
    pub title: Option<String>,
}

/// 派发方标签：调用方是 Agent 对话时就是同 id 的对话标签（对话 id = 标签 id）；
/// 否则按会话 / launchId 找终端标签（见 [`dispatcher_tab_id`]）。
pub fn dispatcher_tab(
    locations: Option<&[TabLocation]>,
    snapshot: Option<&TerminalAdoptionSnapshot>,
    caller_launch_id: Option<&str>,
    dispatcher_session_id: Option<&str>,
    caller_chat_id: Option<&str>,
) -> Option<DispatcherTab> {
    let title_of = |tab_id: &str| {
        locations?
            .iter()
            .find(|location| location.tab.id == tab_id)?
            .tab
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
    };
    if let Some(chat_id) = caller_chat_id {
        let found = locations?.iter().any(|location| location.tab.id == chat_id);
        return found.then(|| DispatcherTab {
            tab_id: chat_id.to_string(),
            title: title_of(chat_id),
        });
    }
    let tab_id = dispatcher_tab_id(locations, snapshot, caller_launch_id, dispatcher_session_id)?;
    let title = title_of(&tab_id);
    Some(DispatcherTab { tab_id, title })
}

/// 派发时解析派发方标签。无调用方身份时不查前端。
pub async fn resolve_dispatcher_tab(
    state: &AppState,
    caller_launch_id: Option<&str>,
    dispatcher_session_id: Option<&str>,
    caller_chat_id: Option<&str>,
) -> Option<DispatcherTab> {
    if caller_launch_id.is_none() && dispatcher_session_id.is_none() && caller_chat_id.is_none() {
        return None;
    }
    let (locations, snapshot) = tokio::join!(
        query_tab_locations_for_enrich(state.ui.as_ref()),
        backend_call(state, |backend| backend.adoption_snapshot()),
    );
    dispatcher_tab(
        locations.as_deref(),
        snapshot.ok().as_ref(),
        caller_launch_id,
        dispatcher_session_id,
        caller_chat_id,
    )
}

const QUEUED_DELIVERY_NOTE: &str =
    "queued 只表示已持久化、不保证送达。目标会话终止时会转投该标签的新会话；没有新会话就暂停，可用 delivery_queue 查看、重试或丢弃";

pub async fn message_tab(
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
    let (locations, snapshot) = tokio::join!(
        query_tab_locations(state.ui.as_ref(), PANES_QUERY_TIMEOUT),
        backend_call(state, |backend| backend.adoption_snapshot()),
    );
    let snapshot = snapshot
        .map_err(|error| warn!(error = %error, "tab-messaging: 读取后端会话档案失败"))
        .ok();
    let target = match resolve_tab_target(locations.as_deref(), snapshot.as_ref(), tab_id) {
        Ok(target) => target,
        Err(error) => return format!("错误: {error}"),
    };
    let runtime = CollabCtx::from_app_state(state);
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
    let guest = caller_guest_from_extensions(extensions);
    let sender = caller_sender_label(
        locations.as_deref(),
        caller_launch_id.as_deref(),
        caller_session.as_deref(),
        guest.as_ref(),
    );
    let route = TabMessageRoute {
        tab_id: tab_id.to_string(),
        sender_tab_id: caller_tab_id(
            locations.as_deref(),
            snapshot.as_ref(),
            caller_launch_id.as_deref(),
            caller_session.as_deref(),
        ),
        sender_session_id: caller_session.clone(),
        reroutes: 0,
        notice: false,
    };
    let fallback_dir = state.app_paths.data_dir().to_string_lossy().to_string();
    let body = externalize_long_prompt(
        target.project_path.as_deref().unwrap_or(&fallback_dir),
        &uuid::Uuid::new_v4().to_string(),
        sanitize_message_body(&params.message),
    );
    let directive = build_tab_message_directive(
        &target,
        compose_tab_message(&sender, &body),
        params.submit.unwrap_or(true),
        route,
    );
    let directive_id = directive.id.clone();
    info!(
        tab_id,
        session_id = %target.session_id,
        directive_id = %directive_id,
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
        "directiveId": directive_id,
        "delivery": delivery,
        "resolvedVia": target.via,
    });
    if delivery == "queued" {
        result["note"] = serde_json::Value::String(QUEUED_DELIVERY_NOTE.to_string());
    }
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
pub fn enrich_session_json(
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
pub fn index_locations_by_session(locations: &[TabLocation]) -> HashMap<&str, &TabLocation> {
    let mut index = HashMap::new();
    for location in locations {
        for session_id in location.session_ids() {
            index.entry(session_id).or_insert(location);
        }
    }
    index
}

pub async fn list_sessions_json(state: &AppState) -> String {
    let statuses = match query_all_session_statuses_detailed(state).await {
        Ok(statuses) => statuses,
        Err(error) => return format!("错误: 获取会话列表失败: {}", error),
    };
    let (locations, snapshot) = tokio::join!(
        query_tab_locations_for_enrich(state.ui.as_ref()),
        backend_call(state, |backend| backend.adoption_snapshot()),
    );
    let locations = locations.unwrap_or_default();
    let index = index_locations_by_session(&locations);
    let provenance = snapshot
        .map(|snapshot| snapshot.provenance)
        .unwrap_or_default();
    let ids = statuses
        .iter()
        .map(|status| status.info.session_id.clone())
        .collect();
    let exchanges = session_exchanges(state, ids, EXCHANGE_LIST_CHARS).await;
    let sessions: Vec<serde_json::Value> = statuses
        .iter()
        .zip(&exchanges)
        .map(|(status, exchange)| {
            let mut value = session_status_json(status);
            exchange.attach(&mut value);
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
