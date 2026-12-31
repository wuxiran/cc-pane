//! 阶段 2 接缝（docs/121 §3.3）：把 `AppHandle` 的三种用途拆成端口。
//!
//! - [`OrchestratorUi`]：前端事件（emit / emit_to）、`pending_queries` 往返查询、
//!   `orchestrator-launch-task` 播报、ccchan 气泡；Tauri 实现是 [`TauriUi`]。
//! - [`events`]：编排器发给前端的事件名，前端契约，字符串值不可改。
//! - [`OrchestratorNotifier`]：`NotificationService` 里要 `&AppHandle` 的方法；Tauri 实现是
//!   [`TauriNotifier`]。
//! - [`LateServices`]：替代 `try_state::<Arc<T>>` 的惰性解析器，每次现查、不缓存。
//!
//! payload 一律先序列化成 JSON 文本再经 `emit_str` / `emit_str_to` 发出：
//! 与原来 `emit(&payload)` 在 Tauri 内部 `serde_json::to_string` 的结果逐字节相同
//! （字段顺序按结构体声明；`serde_json::Value` 本就按键排序），同时让端口保持对象安全。
use super::*;
use crate::host_ports;
use crate::notification::NotificationTriggerResult;

/// 前端事件名（前端契约）。值与改造前散落在各处的字面量逐字节一致。
pub mod events {
    /// MCP / REST `launch_task`、`open_terminal_tab` 建好会话后通知前端开标签。
    pub const LAUNCH_TASK: &str = "orchestrator-launch-task";
    pub const OPEN_FOLDER: &str = "orchestrator-open-folder";
    pub const OPEN_FILE: &str = "orchestrator-open-file";
    pub const CLOSE_FILE: &str = "orchestrator-close-file";
    /// 往返查询：`close_tab`，前端按 tabId 关标签后回包。
    pub const CLOSE_TAB: &str = "orchestrator-close-tab";
    /// 往返查询：手机给一个在跑的会话换运行配置，主窗口原位重开后回包（不是 MCP 工具）。
    pub const SWITCH_LAUNCH_PROFILE: &str = "orchestrator-switch-launch-profile";
    /// 往返查询：`list_open_files`。
    pub const QUERY_OPEN_FILES: &str = "orchestrator-query-open-files";
    /// 往返查询：`list_panes` / `message_tab` / plan reconcile。
    pub const QUERY_PANES: &str = "orchestrator-query-panes";
    /// 往返查询：`canvas_get` / `canvas_edit`，前端执行画布命令后回画布摘要。
    pub const CANVAS_COMMAND: &str = "orchestrator-canvas-command";
    /// 往返查询：`gh_pr_merge` 的用户确认框，只发给 [`MAIN_WINDOW`]。
    pub const CONFIRM_GH_MERGE: &str = "orchestrator-confirm-gh-merge";
    /// AI 面板变更（open/update/claim 带回执往返，close 单发）。
    pub const AI_PANEL_CHANGED: &str = "ai-panel-changed";
    pub const STATUS_CHANGED: &str = "orchestrator-status-changed";
    // `workflow-changed` 不在这里：事件名归 core 的 workflow 驱动器所有
    // （`cc_panes_core::services::workflow_driver::WORKFLOW_CHANGED_EVENT`）。
    /// REST `session-started` / `session-identity-cleared` 回写 launch history 后通知前端。
    pub const HISTORY_UPDATED: &str = "history-updated";
    /// REST `/api/plan/tag` 落库后通知前端。
    pub const PLAN_RECORDED: &str = "plan-recorded";
    /// 往返查询：MCP `open_browser_tab`，只发给 [`MAIN_WINDOW`]，前端回实际 tabId。
    pub const OPEN_BROWSER_TAB: &str = "orchestrator-open-browser-tab";
    /// MCP `browser_close` 关掉原生视图后同步前端标签，只发给 [`MAIN_WINDOW`]。
    pub const CLOSE_BROWSER_TAB: &str = "orchestrator-close-browser-tab";
    /// hook `PromptBefore` → 布局条气泡；名字归 `session_prompt_service` 所有。
    pub const SESSION_LAST_PROMPT: &str = crate::session_prompt::SESSION_LAST_PROMPT_EVENT;
    // `bots-changed`（Bot 增删改）不在这里：事件名与发送策略都归
    // `bot_service::emit_changed_via`，端口路径只提供 emit 闭包。
    /// `emit_to` 的主窗口标签。
    pub const MAIN_WINDOW: &str = "main";
}

/// 前端往返查询的 pending 表（request_id → oneshot 发送端），与
/// `respond_orchestrator_query` 命令共用同一个 `Arc`。
pub type PendingQueryMap = Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<String>>>>;

/// 前端应答：按 request_id 取走 pending 发送端并投递。没有匹配（已超时清理、
/// 发送失败已清理、或另一个 webview 先应答）时静默丢弃，返回 `false`。
pub fn deliver_frontend_reply(pending: &PendingQueryMap, request_id: &str, data: String) -> bool {
    let mut queries = pending.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tx) = queries.remove(request_id) {
        let _ = tx.send(data);
        true
    } else {
        false
    }
}

/// 与 Tauri `emit(&payload)` 同序同文：先校验事件名（`EventName::new` 的规则与
/// `IllegalEventName` 错误文本），再序列化（失败时为 `tauri::Error::Json` 的 `JSON error: …`）。
///
/// 错误文本按 tauri 2.11 `tauri::Error` 的 `#[error(..)]` 原样手写，不再借用 `tauri::Error`
/// （docs/123 S6：端口宿主无关）；`ports_tests::emit_errors_match_tauri_text_and_order`
/// 仍拿真实的 `tauri::Error` 文本比对，tauri 升级改了措辞会在那里失败。
pub fn event_payload_json<S: Serialize + ?Sized>(
    event: &str,
    payload: &S,
) -> std::result::Result<String, String> {
    let valid = event
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '/' | ':' | '_'));
    if !valid {
        return Err(format!(
            "only alphanumeric, '-', '/', ':', '_' permitted for event names: {event:?}"
        ));
    }
    serde_json::to_string(payload).map_err(|error| format!("JSON error: {error}"))
}

/// 编排器对前端的全部 UI 能力。实现必须线程安全：listener 闭包和多个 runtime 共用。
pub trait OrchestratorUi: Send + Sync {
    /// Only a remote host mirrors a successfully processed hook to desktop observers.
    fn observe_hook(
        &self,
        _session_id: &str,
        _event: &str,
        _binding: Option<&str>,
        _payload: &serde_json::Value,
    ) {
    }

    /// 广播事件；`payload_json` 是已序列化的 JSON 文本。
    fn emit_json(&self, event: &str, payload_json: String) -> std::result::Result<(), String>;
    /// 只发给指定窗口（如 [`events::MAIN_WINDOW`]）。
    fn emit_json_to(
        &self,
        target: &str,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String>;
    /// 往返查询的 pending 表。
    fn pending_queries(&self) -> &PendingQueryMap;
    /// ccchan 桌宠气泡：要先拉起 ccchan 窗口，属于 Tauri 原生能力。
    fn ccchan_say(&self, text: String, duration_ms: u64) -> std::result::Result<(), String>;
    /// 宿主此刻是否允许发前端事件（桌面：Windows WebView2 恢复期间暂停，见
    /// `webview_reliability::webview_emits_allowed`）。没有这种暂停的宿主用默认值。
    fn emits_allowed(&self) -> bool {
        true
    }
    /// 前端会不会应答往返查询（docs/123 §8.4.1）。不应答的宿主（daemon）让
    /// [`query_frontend`](dyn OrchestratorUi::query_frontend) 立即以
    /// [`FrontendQueryError::Emit`] 降级，而不是白等到超时。桌面用默认值。
    fn answers_queries(&self) -> bool {
        true
    }

    /// 不在桌面上直接落位时，标签是否仍在等待桌面接管。
    fn launch_pending(&self, _session_id: &str) -> bool {
        false
    }

    /// 新会话已建好，通知前端开标签（`orchestrator-launch-task`）。
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String> {
        self.emit_json(
            events::LAUNCH_TASK,
            event_payload_json(events::LAUNCH_TASK, event)?,
        )
    }
}

/// 发送失败时往返查询怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnEmitError {
    /// 忽略发送错误，照常等到超时（`list_open_files`、`list_panes`、`message_tab` 的旧行为）。
    KeepWaiting,
    /// 立刻清理 pending 并返回 [`FrontendQueryError::Emit`]。
    Abort,
}

/// 一次前端往返查询的参数。payload 里携带 `request_id` 的字段由调用方自己放
/// （`OrchestratorQueryEvent.requestId`、AI 面板的 `deliveryId`、gh 确认框的 `requestId`）。
pub struct FrontendQuery<'a> {
    pub event: &'a str,
    /// `Some(label)` → `emit_to(label, …)`；`None` → 广播。
    pub target: Option<&'a str>,
    pub request_id: String,
    pub timeout: std::time::Duration,
    pub on_emit_error: OnEmitError,
}

#[derive(Debug)]
pub enum FrontendQueryError {
    /// 发送失败（仅 [`OnEmitError::Abort`]），pending 已清理。
    Emit(String),
    /// 发送端被丢弃（pending 被别处移除但没应答）。
    Closed(tokio::sync::oneshot::error::RecvError),
    /// 超时，pending 已清理；之后的迟到应答会被 [`deliver_frontend_reply`] 丢弃。
    Timeout,
}

impl dyn OrchestratorUi + '_ {
    /// 广播事件（payload 先序列化）。
    pub fn emit<S: Serialize + ?Sized>(
        &self,
        event: &str,
        payload: &S,
    ) -> std::result::Result<(), String> {
        self.emit_json(event, event_payload_json(event, payload)?)
    }

    /// 定向发事件（payload 先序列化）。
    pub fn emit_to<S: Serialize + ?Sized>(
        &self,
        target: &str,
        event: &str,
        payload: &S,
    ) -> std::result::Result<(), String> {
        self.emit_json_to(target, event, event_payload_json(event, payload)?)
    }

    /// 前端往返：**先**登记 pending 再发事件（前端可能在 emit 返回前就应答），
    /// 等应答或超时；超时 / 发送失败（Abort）时清理 pending。
    pub async fn query_frontend<S: Serialize + Sync + ?Sized>(
        &self,
        query: FrontendQuery<'_>,
        payload: &S,
    ) -> std::result::Result<String, FrontendQueryError> {
        let FrontendQuery {
            event,
            target,
            request_id,
            timeout,
            on_emit_error,
        } = query;
        if !self.answers_queries() {
            return Err(FrontendQueryError::Emit(format!(
                "no frontend answers queries on this host ({event})"
            )));
        }
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let remove_pending = || {
            self.pending_queries()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&request_id);
        };
        self.pending_queries()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request_id.clone(), tx);
        let sent = match target {
            Some(target) => self.emit_to(target, event, payload),
            None => self.emit(event, payload),
        };
        if let Err(error) = sent {
            if on_emit_error == OnEmitError::Abort {
                remove_pending();
                return Err(FrontendQueryError::Emit(error));
            }
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(data)) => Ok(data),
            Ok(Err(error)) => Err(FrontendQueryError::Closed(error)),
            Err(_) => {
                remove_pending();
                Err(FrontendQueryError::Timeout)
            }
        }
    }
}

// ============ OrchestratorNotifier（阶段 2.2） ============

/// 桌面通知（系统通知 + 右下角卡片 + IM 转发）。包装 `NotificationService` 里要
/// `&AppHandle` 的方法；设置读取、去重、默认值都仍在 `NotificationService` 内部。
pub trait OrchestratorNotifier: Send + Sync {
    /// AI / REST / workflow 主动发的通知。`source` 的默认值由调用方决定
    /// （MCP `"mcp"`、REST `"api"`、workflow 自带 `"workflow"`），见 [`trigger_with_default_source`]。
    fn trigger(
        &self,
        request: NotificationRequest,
    ) -> std::result::Result<NotificationTriggerResult, String>;
    fn turn_end(
        &self,
        session_id: &str,
        turn_seq: u64,
        summary: Option<&str>,
        group_key: Option<String>,
    );
    fn waiting_input(&self, session_id: &str, group_key: Option<String>);
    fn error(&self, session_id: &str, error_type: Option<&str>, group_key: Option<String>);
    fn session_exited(&self, session_id: &str, exit_code: i32, group_key: Option<String>);
    fn slow_tool(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: Option<&str>,
        seconds: u64,
        group_key: Option<String>,
    );
}

/// 调用方没给 `source` 时补上默认值再触发；错误原样返回。
pub fn trigger_with_default_source(
    notifier: &dyn OrchestratorNotifier,
    mut request: NotificationRequest,
    default_source: &str,
) -> std::result::Result<NotificationTriggerResult, String> {
    if request.source.is_none() {
        request.source = Some(default_source.to_string());
    }
    notifier.trigger(request)
}

// ============ LateServices（阶段 2.3） ============

/// 惰性服务解析器：每次 [`Late::get`] 都现查一次，**不缓存**结果——尤其不缓存「缺失」。
///
/// 替代 `app_handle.try_state::<Arc<T>>()`：有些服务在 `setup` 期间甚至更晚才 manage，
/// 编排器 `start()` 时可能还拿不到；一次性解析或缓存 `None` 都会改变初始化顺序下的行为。
/// 拿不到时的回退（如 `McpHubService` 自建一份）仍由调用点在调用那一刻决定。
pub struct Late<T: ?Sized + Send + Sync + 'static> {
    resolve: Arc<dyn Fn() -> Option<Arc<T>> + Send + Sync>,
}

impl<T: ?Sized + Send + Sync + 'static> Clone for Late<T> {
    fn clone(&self) -> Self {
        Self {
            resolve: self.resolve.clone(),
        }
    }
}

impl<T: ?Sized + Send + Sync + 'static> Late<T> {
    pub fn new(resolve: impl Fn() -> Option<Arc<T>> + Send + Sync + 'static) -> Self {
        Self {
            resolve: Arc::new(resolve),
        }
    }

    pub fn get(&self) -> Option<Arc<T>> {
        (self.resolve)()
    }

    /// 同一个解析器换个视图（如具体服务 → 端口 trait 对象）：每次 `get` 仍只现查一次，不缓存。
    pub fn erased<U: ?Sized + Send + Sync + 'static>(self, erase: fn(Arc<T>) -> Arc<U>) -> Late<U> {
        Late::new(move || self.get().map(erase))
    }
}

/// 编排器经 `try_state` 取用的、宿主无关代码会用到的服务（browser 的 `BrowserTabManager`
/// 除外，归 2.5）：core 类型直接持有，src-tauri 的服务只经 `crate::host_ports`
/// 的窄 trait（docs/123 S6 第二片）。只给桌面工具 / 组合根用的见 [`DesktopLateServices`]。
#[derive(Clone)]
pub struct LateServices {
    pub workflow: Late<cc_panes_core::services::WorkflowService>,
    /// 派发归属的 Bot 名（`BotService`）。
    pub bot_names: Late<dyn host_ports::BotNameLookup>,
    /// 派发归属的 Agent 对话标题（`AcpChatService`）。
    pub acp_chat: Late<dyn host_ports::AgentChatTitles>,
    pub transfer: Late<cc_panes_core::services::TransferService>,
    pub device_tokens: Late<cc_panes_core::services::DeviceTokenService>,
    pub github_cli: Late<cc_panes_core::services::github_cli::GithubCliService>,
    pub cursor_bridge_hub: Late<CursorBridgeHub>,
    /// 通知卡片的轮次计时（`NotifyPopupService`）。
    pub notify_popup: Late<dyn host_ports::TurnClock>,
    /// hook 热路径的重负载命令台账（`HeavyCommandRecorder`）。
    pub heavy_command_recorder: Late<dyn host_ports::HookCommandRecorder>,
    pub session_index: Late<cc_panes_core::services::SessionIndexService>,
    pub mcp_hub: Late<cc_panes_core::services::McpHubService>,
    /// 工作台（docs/118）：hook 喂 prompt / clear / transcript，MCP 读写任务。
    pub workbench: Late<cc_panes_core::services::WorkbenchService>,
    /// 标签定时任务（docs/127）。
    pub tab_schedules: Late<cc_panes_core::services::TabScheduleService>,
    /// 编排宿主租约仓库（docs/123 §5.2，S1）：`start()` 用它申请并心跳租约。
    pub orchestration_lease: Late<cc_panes_core::repository::LeaseRepository>,
}
