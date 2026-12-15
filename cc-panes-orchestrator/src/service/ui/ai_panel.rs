//! AI 面板：注册表与校验、调用会话归属（scope）、持久化与前端投递回执、MCP 工具
//! （`ai_panel_tool_router`，在 `McpToolHandler::tool_router()` 里合并）。
use super::*;

pub const AI_PANEL_CONTENT_MAX_BYTES: usize = 256 * 1024;
pub const AI_PANEL_EVENT_PAYLOAD_MAX_BYTES: usize = 4 * 1024;
pub const AI_PANEL_EVENTS_MAX_ITEMS: usize = 100;
pub const AI_PANELS_MAX_PER_SESSION: usize = 3;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AiPanelFormat {
    Html,
    Markdown,
}

/// 调用方请求的展示形态。`Auto` 表示完全听用户偏好（`autoOpen` + `position`）；
/// `Dialog`/`Dock` 是显式请求，可盖过 `autoOpen=false`，但仍受用户的
/// 「允许 AI 请求弹出面板」总闸约束；`Silent` 表示只标未读、绝不打扰。
#[derive(
    Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum AiPanelDisplay {
    #[default]
    Auto,
    Dialog,
    Dock,
    Silent,
}

impl AiPanelFormat {
    fn as_str(self) -> &'static str {
        match self {
            AiPanelFormat::Html => "html",
            AiPanelFormat::Markdown => "markdown",
        }
    }

    /// 历史行里的 format 落库为字符串；读不出来时退回 Markdown
    /// （渲染成纯文本总比把未知内容当 HTML 塞进 iframe 安全）。
    fn from_stored(value: &str) -> Self {
        match value {
            "html" => AiPanelFormat::Html,
            _ => AiPanelFormat::Markdown,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPanel {
    pub panel_id: String,
    pub title: String,
    pub format: AiPanelFormat,
    pub content: String,
    pub driver_name: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPanelEvent {
    pub seq: u64,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
    pub at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiPanelChangedEvent {
    operation: String,
    panel_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    panel: Option<AiPanel>,
    /// 调用方请求的展示形态；`close` 操作固定为 `Auto`（前端忽略）。
    display: AiPanelDisplay,
    /// 回执 request id。为 `None` 时前端不需要应答（如 `close`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_id: Option<String>,
}

/// `close` 单发事件：不带 panel 与 deliveryId（前端无需回执），display 固定 `Auto`。
pub fn ai_panel_closed_event(panel_id: String) -> AiPanelChangedEvent {
    AiPanelChangedEvent {
        operation: "close".to_string(),
        panel_id,
        panel: None,
        display: AiPanelDisplay::Auto,
        delivery_id: None,
    }
}

pub struct AiPanelRecord {
    owner_session_id: String,
    panel: AiPanel,
    events: VecDeque<AiPanelEvent>,
    next_seq: u64,
}

#[derive(Default)]
pub struct AiPanelRegistry {
    panels: HashMap<String, AiPanelRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiPanelClaimResult {
    Claimed,
    AlreadyOwned,
}

impl AiPanelRegistry {
    fn open(
        &mut self,
        owner_session_id: &str,
        driver_name: &str,
        title: &str,
        format: AiPanelFormat,
        content: &str,
        panel_id: Option<&str>,
    ) -> std::result::Result<AiPanel, String> {
        validate_ai_panel_title(title)?;
        validate_ai_panel_content(content)?;
        let panel_id = match panel_id {
            Some(panel_id) => validate_ai_panel_id(panel_id)?.to_string(),
            None => uuid::Uuid::new_v4().to_string(),
        };

        if let Some(existing) = self.panels.get_mut(&panel_id) {
            ensure_ai_panel_owner(existing, owner_session_id)?;
            existing.panel.title = title.trim().to_string();
            existing.panel.format = format;
            existing.panel.content = content.to_string();
            existing.panel.driver_name = driver_name.to_string();
            existing.panel.updated_at = chrono::Utc::now().to_rfc3339();
            return Ok(existing.panel.clone());
        }

        let owned_count = self
            .panels
            .values()
            .filter(|panel| panel.owner_session_id == owner_session_id)
            .count();
        if owned_count >= AI_PANELS_MAX_PER_SESSION {
            return Err(format!(
                "每个会话最多打开 {} 个 AI 面板；请先关闭不再使用的面板",
                AI_PANELS_MAX_PER_SESSION
            ));
        }

        let panel = AiPanel {
            panel_id: panel_id.clone(),
            title: title.trim().to_string(),
            format,
            content: content.to_string(),
            driver_name: driver_name.to_string(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        self.panels.insert(
            panel_id,
            AiPanelRecord {
                owner_session_id: owner_session_id.to_string(),
                panel: panel.clone(),
                events: VecDeque::new(),
                next_seq: 1,
            },
        );
        Ok(panel)
    }

    fn update(
        &mut self,
        owner_session_id: &str,
        panel_id: &str,
        content: &str,
        title: Option<&str>,
    ) -> std::result::Result<AiPanel, String> {
        validate_ai_panel_content(content)?;
        if let Some(title) = title {
            validate_ai_panel_title(title)?;
        }
        let record = self
            .panels
            .get_mut(panel_id)
            .ok_or_else(|| format!("AI 面板 '{}' 不存在", panel_id))?;
        ensure_ai_panel_owner(record, owner_session_id)?;
        record.panel.content = content.to_string();
        if let Some(title) = title {
            record.panel.title = title.trim().to_string();
        }
        record.panel.updated_at = chrono::Utc::now().to_rfc3339();
        Ok(record.panel.clone())
    }

    fn close(
        &mut self,
        owner_session_id: &str,
        panel_id: &str,
    ) -> std::result::Result<AiPanel, String> {
        let record = self
            .panels
            .get(panel_id)
            .ok_or_else(|| format!("AI 面板 '{}' 不存在", panel_id))?;
        ensure_ai_panel_owner(record, owner_session_id)?;
        Ok(self
            .panels
            .remove(panel_id)
            .expect("panel exists after ownership check")
            .panel)
    }

    fn events(
        &self,
        owner_session_id: &str,
        panel_id: &str,
        after_seq: Option<u64>,
    ) -> std::result::Result<Vec<AiPanelEvent>, String> {
        let record = self
            .panels
            .get(panel_id)
            .ok_or_else(|| format!("AI 面板 '{}' 不存在", panel_id))?;
        ensure_ai_panel_owner(record, owner_session_id)?;
        let after_seq = after_seq.unwrap_or(0);
        Ok(record
            .events
            .iter()
            .filter(|event| event.seq > after_seq)
            .cloned()
            .collect())
    }

    pub fn record_event(
        &mut self,
        panel_id: &str,
        action: &str,
        payload: Option<serde_json::Value>,
    ) -> std::result::Result<(), String> {
        validate_ai_panel_action(action)?;
        if let Some(payload) = payload.as_ref() {
            let payload_len = serde_json::to_vec(payload)
                .map_err(|error| format!("事件 payload 无法序列化: {}", error))?
                .len();
            if payload_len > AI_PANEL_EVENT_PAYLOAD_MAX_BYTES {
                return Err(format!(
                    "事件 payload 超过 {} 字节上限",
                    AI_PANEL_EVENT_PAYLOAD_MAX_BYTES
                ));
            }
        }
        let record = self
            .panels
            .get_mut(panel_id)
            .ok_or_else(|| format!("AI 面板 '{}' 不存在", panel_id))?;
        let event = AiPanelEvent {
            seq: record.next_seq,
            action: action.to_string(),
            payload,
            at: chrono::Utc::now().to_rfc3339(),
        };
        record.next_seq += 1;
        record.events.push_back(event);
        while record.events.len() > AI_PANEL_EVENTS_MAX_ITEMS {
            record.events.pop_front();
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<AiPanel> {
        let mut panels = self
            .panels
            .values()
            .map(|record| record.panel.clone())
            .collect::<Vec<_>>();
        panels.sort_by(|left, right| left.updated_at.cmp(&right.updated_at));
        panels
    }

    /// 当前活跃集里该面板的持有者会话（不在活跃集 = 已是历史）。
    fn owner_of(&self, panel_id: &str) -> Option<String> {
        self.panels
            .get(panel_id)
            .map(|record| record.owner_session_id.clone())
    }

    /// 把一个历史面板收进活跃集并交给新持有者。
    ///
    /// 事件环**重新开始**（seq 从 1 计）：老事件属于上一任持有者的对话，
    /// 让新主人从 0 开始轮询，避免它把陈年点击当成刚发生的用户操作。
    /// `expected_owner` 是异步存活探测前看到的持有者。写入前必须再次比较，避免两个
    /// 会话并发认领时都通过旧快照、随后互相覆盖。
    fn claim_if_owner_unchanged(
        &mut self,
        owner_session_id: &str,
        expected_owner: Option<&str>,
        panel: AiPanel,
    ) -> std::result::Result<AiPanelClaimResult, String> {
        let current_owner = self.owner_of(&panel.panel_id);
        if current_owner.as_deref() == Some(owner_session_id) {
            return Ok(AiPanelClaimResult::AlreadyOwned);
        }
        if current_owner.as_deref() != expected_owner {
            return Err(format!(
                "面板 '{}' 的持有者在认领期间发生变化，请刷新后重试",
                panel.panel_id
            ));
        }

        let owned_count = self
            .panels
            .values()
            .filter(|record| record.owner_session_id == owner_session_id)
            .count();
        if owned_count >= AI_PANELS_MAX_PER_SESSION {
            return Err(format!(
                "每个会话最多打开 {} 个 AI 面板；请先关闭不再使用的面板",
                AI_PANELS_MAX_PER_SESSION
            ));
        }

        self.panels.insert(
            panel.panel_id.clone(),
            AiPanelRecord {
                owner_session_id: owner_session_id.to_string(),
                panel,
                events: VecDeque::new(),
                next_seq: 1,
            },
        );
        Ok(AiPanelClaimResult::Claimed)
    }

    pub fn remove_any(&mut self, panel_id: &str) -> bool {
        self.panels.remove(panel_id).is_some()
    }
}

pub fn validate_ai_panel_title(title: &str) -> std::result::Result<(), String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("AI 面板标题不能为空".to_string());
    }
    if title.len() > 512 {
        return Err("AI 面板标题超过 512 字节上限".to_string());
    }
    Ok(())
}

pub fn validate_ai_panel_content(content: &str) -> std::result::Result<(), String> {
    if content.len() > AI_PANEL_CONTENT_MAX_BYTES {
        return Err(format!(
            "AI 面板内容超过 {}KB 上限，请精简后重试",
            AI_PANEL_CONTENT_MAX_BYTES / 1024
        ));
    }
    Ok(())
}

pub fn validate_ai_panel_id(panel_id: &str) -> std::result::Result<&str, String> {
    let panel_id = panel_id.trim();
    if panel_id.is_empty() || panel_id.len() > 128 {
        return Err("panelId 必须为 1..=128 个字符".to_string());
    }
    if !panel_id
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err("panelId 只能包含 ASCII 字母、数字、'-' 或 '_'".to_string());
    }
    Ok(panel_id)
}

pub fn validate_ai_panel_action(action: &str) -> std::result::Result<(), String> {
    if action.is_empty() || action.len() > 128 {
        return Err("AI 面板事件 action 必须为 1..=128 个字符".to_string());
    }
    if !action.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | ':')
    }) {
        return Err("AI 面板事件 action 包含不允许的字符".to_string());
    }
    Ok(())
}

pub fn ensure_ai_panel_owner(
    record: &AiPanelRecord,
    owner_session_id: &str,
) -> std::result::Result<(), String> {
    if record.owner_session_id != owner_session_id {
        return Err("拒绝操作：不能访问其他会话创建的 AI 面板".to_string());
    }
    Ok(())
}

/// 面板的归属信息：展示名 + 工作空间 + 项目路径。
pub struct AiPanelScope {
    driver_name: String,
    workspace_name: Option<String>,
    project_path: Option<String>,
}

pub fn unclassified_ai_panel_scope(session_id: &str) -> AiPanelScope {
    AiPanelScope {
        driver_name: session_id.to_string(),
        workspace_name: None,
        project_path: None,
    }
}

/// 解析调用会话的面板归属。协作任务优先采用 TaskBinding；普通 GUI/MCP 启动
/// 不会自动创建 TaskBinding，因此再按 PTY session id 回退到 launch history。
pub fn resolve_ai_panel_scope_from_services(
    task_binding_service: &cc_panes_core::services::TaskBindingService,
    launch_history_service: &LaunchHistoryService,
    session_id: &str,
) -> AiPanelScope {
    match task_binding_service.find_by_session_id(session_id) {
        Ok(Some(binding)) => AiPanelScope {
            driver_name: binding.title,
            workspace_name: binding.workspace_name,
            project_path: Some(binding.project_path),
        },
        Ok(None) => match launch_history_service.find_by_pty_session_id(session_id) {
            Ok(Some(record)) => AiPanelScope {
                driver_name: session_id.to_string(),
                workspace_name: record.workspace_name,
                project_path: Some(record.project_path),
            },
            Ok(None) => unclassified_ai_panel_scope(session_id),
            Err(error) => {
                warn!(session_id = %session_id, err = %error, "failed to resolve ai panel launch history scope");
                unclassified_ai_panel_scope(session_id)
            }
        },
        Err(error) => {
            warn!(session_id = %session_id, err = %error, "failed to resolve ai panel scope");
            unclassified_ai_panel_scope(session_id)
        }
    }
}

pub fn resolve_ai_panel_scope(state: &AppState, session_id: &str) -> AiPanelScope {
    resolve_ai_panel_scope_from_services(
        &state.task_binding_service,
        &state.launch_history_service,
        session_id,
    )
}

/// 把面板写进历史库。
///
/// 落库失败只记日志、不回传错误：持久化是历史功能的增值，
/// 不该让一次数据库抖动把正常的面板展示也拖垮。
pub fn persist_ai_panel(
    state: &AppState,
    panel: &AiPanel,
    owner_session_id: Option<&str>,
    workspace_name: Option<String>,
    project_path: Option<String>,
) {
    // 与用户删除共用注册表锁，并在写库前重验持有者。这样一个已经从注册表取到旧
    // panel 快照的并发 update，不会在 delete/close 之后把历史行重新写回来。
    let registry = state
        .ai_panels
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(owner_session_id) = owner_session_id {
        if registry.owner_of(&panel.panel_id).as_deref() != Some(owner_session_id) {
            warn!(panel_id = %panel.panel_id, "skipping stale ai panel persist after ownership change");
            return;
        }
    }
    let stored = cc_panes_core::models::ai_panel::StoredAiPanel {
        panel_id: panel.panel_id.clone(),
        workspace_name,
        project_path,
        title: panel.title.clone(),
        format: panel.format.as_str().to_string(),
        content: panel.content.clone(),
        driver_name: panel.driver_name.clone(),
        owner_session_id: owner_session_id.map(str::to_string),
        // ON CONFLICT 分支不覆盖 created_at，所以这里传当前时间对已有行是无害的
        created_at: panel.updated_at.clone(),
        updated_at: panel.updated_at.clone(),
    };
    if let Err(error) = state.ai_panel_repo.upsert(&stored) {
        warn!(panel_id = %panel.panel_id, err = %error, "ai panel history persist failed");
    }
}

/// 读取历史行里已记录的归属；行不存在（面板早于本功能创建）则回退到实时解析。
pub fn stored_or_resolved_scope(
    state: &AppState,
    panel_id: &str,
    session_id: &str,
) -> (Option<String>, Option<String>) {
    match state.ai_panel_repo.get(panel_id) {
        Ok(Some(stored)) => (stored.workspace_name, stored.project_path),
        _ => {
            let scope = resolve_ai_panel_scope(state, session_id);
            (scope.workspace_name, scope.project_path)
        }
    }
}

/// 前端回执等待上限。回执是一次同步 store 操作，毫秒级即可返回；
/// 面板推送是高频交互，不该像 `list_open_files` 那样让调用方干等 5 秒。
pub const AI_PANEL_DELIVERY_TIMEOUT_MS: u64 = 1500;

/// 把 `delivery` 翻译成给 AI 转述用的人话。
pub fn ai_panel_delivery_hint(delivery: &str) -> &'static str {
    match delivery {
        "dialog" => "面板已作为弹框打开，用户当前可见。",
        "dock" => "面板已在右侧 Dock 打开，用户当前可见。",
        "unread" => {
            "面板未展示，只在 AI 面板入口标了未读角标（用户关闭了自动打开，或关闭了\
             「允许 AI 请求弹出面板」总闸，或本次显式传了 display=silent）。\
             请如实告诉用户去右侧 Dock/左栏的 AI 面板入口查看，不要说“已弹出”。"
        }
        "disabled" => "AI 面板模块已被用户禁用：面板数据已保存，但当前没有任何可见入口。",
        _ => {
            "前端未在 1.5 秒内回执，无法确认是否展示（app 可能未运行、窗口已最小化或 \
             webview 已失效）。不要断言面板已弹出。"
        }
    }
}

/// 广播面板变更并等待前端回执真实投递结果。
///
/// 复用 `pending_queries` 往返通道（前端经 `respond_orchestrator_query` 应答）。
/// 多 webview 并存时 `queries.remove()` 天然是首个回执胜出，后到的静默丢弃。
pub async fn emit_ai_panel_change_and_await_delivery(
    ui: &dyn ports::OrchestratorUi,
    operation: &str,
    panel: &AiPanel,
    display: AiPanelDisplay,
) -> (String, &'static str) {
    let delivery_id = uuid::Uuid::new_v4().to_string();
    let event = AiPanelChangedEvent {
        operation: operation.to_string(),
        panel_id: panel.panel_id.clone(),
        panel: Some(panel.clone()),
        display,
        delivery_id: Some(delivery_id.clone()),
    };
    let query = ports::FrontendQuery {
        event: events::AI_PANEL_CHANGED,
        target: None,
        request_id: delivery_id,
        timeout: std::time::Duration::from_millis(AI_PANEL_DELIVERY_TIMEOUT_MS),
        on_emit_error: ports::OnEmitError::Abort,
    };
    let delivery = match ui.query_frontend(query, &event).await {
        Ok(data) => serde_json::from_str::<serde_json::Value>(&data)
            .ok()
            .and_then(|value| {
                value
                    .get("delivery")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "unknown".to_string()),
        Err(ports::FrontendQueryError::Emit(error)) => {
            warn!(panel_id = %panel.panel_id, err = %error, "ai panel emit failed");
            return ("unknown".to_string(), ai_panel_delivery_hint("unknown"));
        }
        Err(_) => "unknown".to_string(),
    };

    let hint = ai_panel_delivery_hint(&delivery);
    (delivery, hint)
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpOpenAiPanelParams {
    title: String,
    format: AiPanelFormat,
    content: String,
    panel_id: Option<String>,
    display: Option<AiPanelDisplay>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpUpdateAiPanelParams {
    panel_id: String,
    content: String,
    title: Option<String>,
    display: Option<AiPanelDisplay>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpAiPanelIdParams {
    panel_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McpGetAiPanelEventsParams {
    panel_id: String,
    after_seq: Option<u64>,
}

#[tool_router(router = ai_panel_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 打开（或按 panelId 替换）本会话的 AI 面板。display: auto / dialog / dock / silent。
    /// 返回值 delivery 才是真实投递结果，别把调用成功当成用户已看见。
    #[tool]
    pub(crate) async fn open_ai_panel(
        &self,
        Parameters(params): Parameters<McpOpenAiPanelParams>,
        CallerLaunchId(caller_launch_id): CallerLaunchId,
    ) -> String {
        let owner_session_id = match resolve_caller_session_id_for_launch_id(
            &self.state,
            caller_launch_id.as_deref(),
            "open_ai_panel",
        ) {
            Ok(session_id) => session_id,
            Err(error) => return format!("错误: {}", error),
        };
        let scope = resolve_ai_panel_scope(&self.state, &owner_session_id);
        let driver_name = scope.driver_name.clone();
        let panel = {
            let mut registry = self
                .state
                .ai_panels
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            registry.open(
                &owner_session_id,
                &driver_name,
                &params.title,
                params.format,
                &params.content,
                params.panel_id.as_deref(),
            )
        };
        match panel {
            Ok(panel) => {
                persist_ai_panel(
                    &self.state,
                    &panel,
                    Some(&owner_session_id),
                    scope.workspace_name,
                    scope.project_path,
                );
                let (delivery, hint) = emit_ai_panel_change_and_await_delivery(
                    self.state.ui.as_ref(),
                    "open",
                    &panel,
                    params.display.unwrap_or_default(),
                )
                .await;
                serde_json::json!({
                    "panelId": panel.panel_id,
                    "delivery": delivery,
                    "hint": hint,
                })
                .to_string()
            }
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 整块替换本会话 AI 面板内容；display 与 open_ai_panel 相同，同样看 delivery。
    #[tool]
    pub(crate) async fn update_ai_panel(
        &self,
        Parameters(params): Parameters<McpUpdateAiPanelParams>,
        CallerLaunchId(caller_launch_id): CallerLaunchId,
    ) -> String {
        let owner_session_id = match resolve_caller_session_id_for_launch_id(
            &self.state,
            caller_launch_id.as_deref(),
            "update_ai_panel",
        ) {
            Ok(session_id) => session_id,
            Err(error) => return format!("错误: {}", error),
        };
        let panel = self
            .state
            .ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .update(
                &owner_session_id,
                &params.panel_id,
                &params.content,
                params.title.as_deref(),
            );
        match panel {
            Ok(panel) => {
                let (workspace_name, project_path) =
                    stored_or_resolved_scope(&self.state, &panel.panel_id, &owner_session_id);
                persist_ai_panel(
                    &self.state,
                    &panel,
                    Some(&owner_session_id),
                    workspace_name,
                    project_path,
                );
                let (delivery, hint) = emit_ai_panel_change_and_await_delivery(
                    self.state.ui.as_ref(),
                    "update",
                    &panel,
                    params.display.unwrap_or_default(),
                )
                .await;
                serde_json::json!({
                    "panelId": panel.panel_id,
                    "delivery": delivery,
                    "hint": hint,
                })
                .to_string()
            }
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 关闭本会话的 AI 面板；内容保留在历史里。
    #[tool]
    pub(crate) async fn close_ai_panel(
        &self,
        Parameters(params): Parameters<McpAiPanelIdParams>,
        CallerLaunchId(caller_launch_id): CallerLaunchId,
    ) -> String {
        let owner_session_id = match resolve_caller_session_id_for_launch_id(
            &self.state,
            caller_launch_id.as_deref(),
            "close_ai_panel",
        ) {
            Ok(session_id) => session_id,
            Err(error) => return format!("错误: {}", error),
        };
        let result = self
            .state
            .ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .close(&owner_session_id, &params.panel_id);
        match result {
            Ok(panel) => {
                // 释放持有者但保留历史行：面板从此可被其他会话认领。
                if let Err(error) = self.state.ai_panel_repo.set_owner(&panel.panel_id, None) {
                    warn!(panel_id = %panel.panel_id, err = %error, "failed to release ai panel owner");
                }
                let event = ai_panel_closed_event(panel.panel_id.clone());
                if let Err(error) = self.state.ui.emit(events::AI_PANEL_CHANGED, &event) {
                    warn!(panel_id = %panel.panel_id, err = %error, "mcp::close_ai_panel failed to emit");
                }
                serde_json::json!({
                    "panelId": panel.panel_id,
                    "archived": true,
                    "hint": "面板已关闭，但内容保留在历史里（右侧 Dock 的 AI 面板，按工作空间分组）。\
                             需要继续用它可以调 claim_ai_panel 重新认领。",
                })
                .to_string()
            }
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 认领一个历史 AI 面板接着用；仍被活会话持有时会拒绝。
    #[tool]
    pub(crate) async fn claim_ai_panel(
        &self,
        Parameters(params): Parameters<McpAiPanelIdParams>,
        CallerLaunchId(caller_launch_id): CallerLaunchId,
    ) -> String {
        let caller_session_id = match resolve_caller_session_id_for_launch_id(
            &self.state,
            caller_launch_id.as_deref(),
            "claim_ai_panel",
        ) {
            Ok(session_id) => session_id,
            Err(error) => return format!("错误: {}", error),
        };

        let stored = match self.state.ai_panel_repo.get(&params.panel_id) {
            Ok(Some(stored)) => stored,
            Ok(None) => return format!("错误: AI 面板 '{}' 不在历史里", params.panel_id),
            Err(error) => return format!("错误: 读取面板历史失败: {}", error),
        };

        // 活跃集里的持有者才需要让位；不在活跃集 = 已是历史，直接可认领。
        let live_owner = self
            .state
            .ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .owner_of(&params.panel_id);
        if let Some(owner) = live_owner.as_ref() {
            if owner == &caller_session_id {
                return serde_json::json!({
                    "panelId": params.panel_id,
                    "claimed": true,
                    "hint": "本会话已经是该面板的持有者，无需认领。",
                })
                .to_string();
            }
            let owner_for_probe = owner.clone();
            let owner_status = backend_call(&self.state, move |backend| {
                backend.get_session_status(&owner_for_probe)
            })
            .await;
            match owner_status {
                Ok(Some(status)) if !status.status.is_terminal() => {
                    return format!(
                        "错误: 面板 '{}' 仍由活跃会话 '{}' 持有；请让它先 close_ai_panel，或等其退出后再认领",
                        params.panel_id, owner
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    return format!(
                        "错误: 无法确认面板 '{}' 的持有会话 '{}' 是否仍存活: {}",
                        params.panel_id, owner, error
                    );
                }
            }
        }

        let panel = AiPanel {
            panel_id: stored.panel_id.clone(),
            title: stored.title.clone(),
            format: AiPanelFormat::from_stored(&stored.format),
            content: stored.content.clone(),
            driver_name: resolve_ai_panel_scope(&self.state, &caller_session_id).driver_name,
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        let claim_result = self
            .state
            .ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .claim_if_owner_unchanged(&caller_session_id, live_owner.as_deref(), panel.clone());
        match claim_result {
            Ok(AiPanelClaimResult::AlreadyOwned) => {
                return serde_json::json!({
                    "panelId": params.panel_id,
                    "claimed": true,
                    "hint": "本会话已经是该面板的持有者，无需认领。",
                })
                .to_string();
            }
            Ok(AiPanelClaimResult::Claimed) => {}
            Err(error) => return format!("错误: {}", error),
        }
        persist_ai_panel(
            &self.state,
            &panel,
            Some(&caller_session_id),
            stored.workspace_name,
            stored.project_path,
        );

        let (delivery, hint) = emit_ai_panel_change_and_await_delivery(
            self.state.ui.as_ref(),
            "open",
            &panel,
            AiPanelDisplay::Auto,
        )
        .await;
        serde_json::json!({
            "panelId": panel.panel_id,
            "claimed": true,
            "delivery": delivery,
            "hint": hint,
        })
        .to_string()
    }

    /// 历史 AI 面板列表（不含正文）；ownerSessionId 为空的可 claim_ai_panel。
    #[tool]
    async fn list_ai_panel_history(&self) -> String {
        match self.state.ai_panel_repo.list_summaries() {
            Ok(panels) => serde_json::json!({
                "panels": panels,
                "total": panels.len(),
            })
            .to_string(),
            Err(error) => format!("错误: 读取面板历史失败: {}", error),
        }
    }

    /// 拉取调用会话自己面板中的用户操作事件。
    #[tool]
    pub(crate) async fn get_ai_panel_events(
        &self,
        Parameters(params): Parameters<McpGetAiPanelEventsParams>,
        CallerLaunchId(caller_launch_id): CallerLaunchId,
    ) -> String {
        let owner_session_id = match resolve_caller_session_id_for_launch_id(
            &self.state,
            caller_launch_id.as_deref(),
            "get_ai_panel_events",
        ) {
            Ok(session_id) => session_id,
            Err(error) => return format!("错误: {}", error),
        };
        match self
            .state
            .ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .events(&owner_session_id, &params.panel_id, params.after_seq)
        {
            Ok(events) => serde_json::json!({ "events": events }).to_string(),
            Err(error) => format!("错误: {}", error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ai_panel_scope_falls_back_to_launch_history_for_unbound_session() {
        let db = Arc::new(
            cc_panes_core::repository::Database::new_fallback().expect("fallback database"),
        );
        let task_binding_service = cc_panes_core::services::TaskBindingService::new(Arc::new(
            cc_panes_core::repository::TaskBindingRepository::new(db.clone()),
        ));
        let launch_history_service = LaunchHistoryService::new(Arc::new(
            cc_panes_core::repository::HistoryRepository::new(db),
        ));
        launch_history_service
            .add_with_pty_session(
                "orch-panel-test",
                "cc-book",
                r"D:\04_workspace_rust\cc-book",
                "pty-panel-test",
                "codex",
                "local",
                None,
                Some("cc-book"),
                Some(r"D:\04_workspace_rust\cc-book"),
                Some(r"D:\04_workspace_rust\cc-book"),
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("insert launch history");

        let scope = resolve_ai_panel_scope_from_services(
            &task_binding_service,
            &launch_history_service,
            "pty-panel-test",
        );

        assert_eq!(scope.driver_name, "pty-panel-test");
        assert_eq!(scope.workspace_name.as_deref(), Some("cc-book"));
        assert_eq!(
            scope.project_path.as_deref(),
            Some(r"D:\04_workspace_rust\cc-book")
        );
    }

    #[test]
    fn test_ai_panel_display_defaults_to_auto_when_caller_omits_it() {
        #[derive(Deserialize)]
        struct Wrapper {
            display: Option<AiPanelDisplay>,
        }

        let omitted: Wrapper = serde_json::from_str("{}").expect("deserialize omitted");
        assert_eq!(omitted.display.unwrap_or_default(), AiPanelDisplay::Auto);

        for (json, expected) in [
            ("\"auto\"", AiPanelDisplay::Auto),
            ("\"dialog\"", AiPanelDisplay::Dialog),
            ("\"dock\"", AiPanelDisplay::Dock),
            ("\"silent\"", AiPanelDisplay::Silent),
        ] {
            let parsed: AiPanelDisplay = serde_json::from_str(json).expect("deserialize display");
            assert_eq!(parsed, expected);
            assert_eq!(serde_json::to_string(&parsed).expect("serialize"), json);
        }
    }

    #[test]
    fn test_ai_panel_changed_event_omits_delivery_id_when_absent() {
        let panel = AiPanel {
            panel_id: "panel-1".to_string(),
            title: "Progress".to_string(),
            format: AiPanelFormat::Markdown,
            content: "# Step 1".to_string(),
            driver_name: "Worker A".to_string(),
            updated_at: "2026-07-26T10:00:00Z".to_string(),
        };

        let with_ack = serde_json::to_value(AiPanelChangedEvent {
            operation: "open".to_string(),
            panel_id: panel.panel_id.clone(),
            panel: Some(panel.clone()),
            display: AiPanelDisplay::Dialog,
            delivery_id: Some("delivery-1".to_string()),
        })
        .expect("serialize open event");
        assert_eq!(with_ack["display"], "dialog");
        assert_eq!(with_ack["deliveryId"], "delivery-1");

        let closed = serde_json::to_value(AiPanelChangedEvent {
            operation: "close".to_string(),
            panel_id: panel.panel_id.clone(),
            panel: None,
            display: AiPanelDisplay::Auto,
            delivery_id: None,
        })
        .expect("serialize close event");
        assert!(closed.get("deliveryId").is_none());
        assert!(closed.get("panel").is_none());
    }

    #[test]
    fn test_ai_panel_delivery_hint_never_claims_visibility_when_unconfirmed() {
        assert!(ai_panel_delivery_hint("dialog").contains("用户当前可见"));
        assert!(ai_panel_delivery_hint("dock").contains("用户当前可见"));
        assert!(ai_panel_delivery_hint("unread").contains("未展示"));
        assert!(ai_panel_delivery_hint("disabled").contains("已被用户禁用"));
        assert!(ai_panel_delivery_hint("unknown").contains("无法确认"));
        // 未知取值一律走保守分支，不能被误读成“已展示”
        assert_eq!(
            ai_panel_delivery_hint("something-new"),
            ai_panel_delivery_hint("unknown")
        );
    }

    #[test]
    fn test_ai_panel_registry_crud_and_owner_enforcement() {
        let mut registry = AiPanelRegistry::default();
        let panel = registry
            .open(
                "session-a",
                "Worker A",
                "Progress",
                AiPanelFormat::Markdown,
                "# Step 1",
                Some("progress"),
            )
            .expect("open panel");
        assert_eq!(panel.panel_id, "progress");
        assert_eq!(panel.format, AiPanelFormat::Markdown);

        let updated = registry
            .update(
                "session-a",
                "progress",
                "<button>Approve</button>",
                Some("Decision"),
            )
            .expect("update own panel");
        assert_eq!(updated.title, "Decision");
        assert_eq!(updated.content, "<button>Approve</button>");

        let error = registry
            .update("session-b", "progress", "stolen", None)
            .expect_err("other session must not update panel");
        assert!(error.contains("其他会话"));
        assert!(registry.close("session-b", "progress").is_err());
        assert!(registry.events("session-b", "progress", None).is_err());

        let closed = registry
            .close("session-a", "progress")
            .expect("close own panel");
        assert_eq!(closed.panel_id, "progress");
        assert!(registry.list().is_empty());
    }

    #[test]
    fn test_ai_panel_registry_enforces_panel_and_content_limits() {
        let mut registry = AiPanelRegistry::default();
        for index in 0..AI_PANELS_MAX_PER_SESSION {
            registry
                .open(
                    "session-a",
                    "Worker A",
                    "Panel",
                    AiPanelFormat::Html,
                    "<p>ok</p>",
                    Some(&format!("panel-{}", index)),
                )
                .expect("open within limit");
        }
        let panel_limit_error = registry
            .open(
                "session-a",
                "Worker A",
                "Panel",
                AiPanelFormat::Html,
                "<p>too many</p>",
                Some("panel-overflow"),
            )
            .expect_err("fourth panel must fail");
        assert!(panel_limit_error.contains("最多打开 3 个"));

        let oversized = "x".repeat(AI_PANEL_CONTENT_MAX_BYTES + 1);
        let content_error = registry
            .update("session-a", "panel-0", &oversized, None)
            .expect_err("oversized content must fail");
        assert!(content_error.contains("256KB"));
    }

    #[test]
    fn test_ai_panel_claim_rechecks_owner_and_enforces_limit() {
        let mut registry = AiPanelRegistry::default();
        let historical = AiPanel {
            panel_id: "history".to_string(),
            title: "History".to_string(),
            format: AiPanelFormat::Markdown,
            content: "content".to_string(),
            driver_name: "Worker".to_string(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };

        registry
            .open(
                "session-a",
                "Worker A",
                "Live",
                AiPanelFormat::Markdown,
                "content",
                Some("history"),
            )
            .expect("live owner");
        let changed = registry
            .claim_if_owner_unchanged("session-b", None, historical.clone())
            .expect_err("a concurrently acquired owner must not be overwritten");
        assert!(changed.contains("发生变化"));

        registry.remove_any("history");
        let removed = registry
            .claim_if_owner_unchanged("session-b", Some("session-a"), historical.clone())
            .expect_err("a concurrently removed panel must not be resurrected");
        assert!(removed.contains("发生变化"));

        registry
            .open(
                "session-a",
                "Worker A",
                "Live",
                AiPanelFormat::Markdown,
                "content",
                Some("history"),
            )
            .expect("restore live owner for successful claim");

        registry
            .claim_if_owner_unchanged("session-b", Some("session-a"), historical)
            .expect("confirmed dead owner can be replaced");
        assert_eq!(registry.owner_of("history").as_deref(), Some("session-b"));

        for index in 0..(AI_PANELS_MAX_PER_SESSION - 1) {
            registry
                .open(
                    "session-b",
                    "Worker B",
                    "Panel",
                    AiPanelFormat::Markdown,
                    "content",
                    Some(&format!("owned-{index}")),
                )
                .expect("fill owner limit");
        }
        let overflow = AiPanel {
            panel_id: "overflow".to_string(),
            title: "Overflow".to_string(),
            format: AiPanelFormat::Markdown,
            content: "content".to_string(),
            driver_name: "Worker B".to_string(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        };
        assert!(registry
            .claim_if_owner_unchanged("session-b", None, overflow)
            .expect_err("claim must share the per-session limit")
            .contains("最多打开 3 个"));
    }

    #[test]
    fn test_ai_panel_event_ring_after_seq_and_payload_limit() {
        let mut registry = AiPanelRegistry::default();
        registry
            .open(
                "session-a",
                "Worker A",
                "Actions",
                AiPanelFormat::Html,
                "<button data-action=\"next\">Next</button>",
                Some("actions"),
            )
            .expect("open panel");

        for index in 1..=105 {
            registry
                .record_event(
                    "actions",
                    "select",
                    Some(serde_json::json!({ "index": index })),
                )
                .expect("record event");
        }
        let events = registry
            .events("session-a", "actions", None)
            .expect("list events");
        assert_eq!(events.len(), AI_PANEL_EVENTS_MAX_ITEMS);
        assert_eq!(events.first().map(|event| event.seq), Some(6));
        assert_eq!(events.last().map(|event| event.seq), Some(105));

        let after = registry
            .events("session-a", "actions", Some(103))
            .expect("list events after sequence");
        assert_eq!(
            after.iter().map(|event| event.seq).collect::<Vec<_>>(),
            vec![104, 105]
        );

        let payload_error = registry
            .record_event(
                "actions",
                "select",
                Some(serde_json::Value::String(
                    "x".repeat(AI_PANEL_EVENT_PAYLOAD_MAX_BYTES),
                )),
            )
            .expect_err("oversized payload must fail");
        assert!(payload_error.contains("4096 字节"));
    }
}
