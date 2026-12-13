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
use crate::services::NotificationTriggerResult;

/// 前端事件名（前端契约）。值与改造前散落在各处的字面量逐字节一致。
pub(crate) mod events {
    /// MCP / REST `launch_task`、`open_terminal_tab` 建好会话后通知前端开标签。
    pub(crate) const LAUNCH_TASK: &str = "orchestrator-launch-task";
    pub(crate) const OPEN_FOLDER: &str = "orchestrator-open-folder";
    pub(crate) const OPEN_FILE: &str = "orchestrator-open-file";
    pub(crate) const CLOSE_FILE: &str = "orchestrator-close-file";
    /// 往返查询：`list_open_files`。
    pub(crate) const QUERY_OPEN_FILES: &str = "orchestrator-query-open-files";
    /// 往返查询：`list_panes` / `message_tab` / plan reconcile。
    pub(crate) const QUERY_PANES: &str = "orchestrator-query-panes";
    /// 往返查询：`gh_pr_merge` 的用户确认框，只发给 [`MAIN_WINDOW`]。
    pub(crate) const CONFIRM_GH_MERGE: &str = "orchestrator-confirm-gh-merge";
    /// AI 面板变更（open/update/claim 带回执往返，close 单发）。
    pub(crate) const AI_PANEL_CHANGED: &str = "ai-panel-changed";
    pub(crate) const STATUS_CHANGED: &str = "orchestrator-status-changed";
    pub(crate) const WORKFLOW_CHANGED: &str = "workflow-changed";
    /// REST `session-started` / `session-identity-cleared` 回写 launch history 后通知前端。
    pub(crate) const HISTORY_UPDATED: &str = "history-updated";
    /// REST `/api/plan/tag` 落库后通知前端。
    pub(crate) const PLAN_RECORDED: &str = "plan-recorded";
    /// hook `PromptBefore` → 布局条气泡；名字归 `session_prompt_service` 所有。
    pub(crate) const SESSION_LAST_PROMPT: &str = crate::services::SESSION_LAST_PROMPT_EVENT;
    /// Bot 增删改；名字归 `bot_service` 所有。
    pub(crate) const BOTS_CHANGED: &str = crate::services::bot_service::BOTS_CHANGED_EVENT;
    /// `emit_to` 的主窗口标签。
    pub(crate) const MAIN_WINDOW: &str = "main";
}

/// 前端往返查询的 pending 表（request_id → oneshot 发送端），与
/// `respond_orchestrator_query` 命令共用同一个 `Arc`。
pub(crate) type PendingQueryMap = Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<String>>>>;

/// 前端应答：按 request_id 取走 pending 发送端并投递。没有匹配（已超时清理、
/// 发送失败已清理、或另一个 webview 先应答）时静默丢弃，返回 `false`。
pub(crate) fn deliver_frontend_reply(
    pending: &PendingQueryMap,
    request_id: &str,
    data: String,
) -> bool {
    let mut queries = pending.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tx) = queries.remove(request_id) {
        let _ = tx.send(data);
        true
    } else {
        false
    }
}

fn payload_json<S: Serialize + ?Sized>(payload: &S) -> std::result::Result<String, String> {
    serde_json::to_string(payload).map_err(|error| error.to_string())
}

/// 编排器对前端的全部 UI 能力。实现必须线程安全：listener 闭包和多个 runtime 共用。
pub(crate) trait OrchestratorUi: Send + Sync {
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

    /// 新会话已建好，通知前端开标签（`orchestrator-launch-task`）。
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String> {
        self.emit_json(events::LAUNCH_TASK, payload_json(event)?)
    }
}

/// 发送失败时往返查询怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnEmitError {
    /// 忽略发送错误，照常等到超时（`list_open_files`、`list_panes`、`message_tab` 的旧行为）。
    KeepWaiting,
    /// 立刻清理 pending 并返回 [`FrontendQueryError::Emit`]。
    Abort,
}

/// 一次前端往返查询的参数。payload 里携带 `request_id` 的字段由调用方自己放
/// （`OrchestratorQueryEvent.requestId`、AI 面板的 `deliveryId`、gh 确认框的 `requestId`）。
pub(crate) struct FrontendQuery<'a> {
    pub(crate) event: &'a str,
    /// `Some(label)` → `emit_to(label, …)`；`None` → 广播。
    pub(crate) target: Option<&'a str>,
    pub(crate) request_id: String,
    pub(crate) timeout: std::time::Duration,
    pub(crate) on_emit_error: OnEmitError,
}

#[derive(Debug)]
pub(crate) enum FrontendQueryError {
    /// 发送失败（仅 [`OnEmitError::Abort`]），pending 已清理。
    Emit(String),
    /// 发送端被丢弃（pending 被别处移除但没应答）。
    Closed(tokio::sync::oneshot::error::RecvError),
    /// 超时，pending 已清理；之后的迟到应答会被 [`deliver_frontend_reply`] 丢弃。
    Timeout,
}

impl dyn OrchestratorUi + '_ {
    /// 广播事件（payload 先序列化）。
    pub(crate) fn emit<S: Serialize + ?Sized>(
        &self,
        event: &str,
        payload: &S,
    ) -> std::result::Result<(), String> {
        self.emit_json(event, payload_json(payload)?)
    }

    /// 定向发事件（payload 先序列化）。
    pub(crate) fn emit_to<S: Serialize + ?Sized>(
        &self,
        target: &str,
        event: &str,
        payload: &S,
    ) -> std::result::Result<(), String> {
        self.emit_json_to(target, event, payload_json(payload)?)
    }

    /// 前端往返：**先**登记 pending 再发事件（前端可能在 emit 返回前就应答），
    /// 等应答或超时；超时 / 发送失败（Abort）时清理 pending。
    pub(crate) async fn query_frontend<S: Serialize + Sync + ?Sized>(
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

/// [`OrchestratorUi`] 的 Tauri 实现。
pub(crate) struct TauriUi {
    app: AppHandle,
    pending_queries: PendingQueryMap,
    ccchan: Arc<CCChanService>,
}

impl TauriUi {
    pub(crate) fn new(
        app: AppHandle,
        pending_queries: PendingQueryMap,
        ccchan: Arc<CCChanService>,
    ) -> Self {
        Self {
            app,
            pending_queries,
            ccchan,
        }
    }
}

impl OrchestratorUi for TauriUi {
    fn emit_json(&self, event: &str, payload_json: String) -> std::result::Result<(), String> {
        self.app
            .emit_str(event, payload_json)
            .map_err(|error| error.to_string())
    }

    fn emit_json_to(
        &self,
        target: &str,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        self.app
            .emit_str_to(target, event, payload_json)
            .map_err(|error| error.to_string())
    }

    fn pending_queries(&self) -> &PendingQueryMap {
        &self.pending_queries
    }

    fn ccchan_say(&self, text: String, duration_ms: u64) -> std::result::Result<(), String> {
        self.ccchan
            .say(&self.app, text, duration_ms)
            .map_err(|error| error.to_string())
    }
}

// ============ OrchestratorNotifier（阶段 2.2） ============

/// 桌面通知（系统通知 + 右下角卡片 + IM 转发）。包装 `NotificationService` 里要
/// `&AppHandle` 的方法；设置读取、去重、默认值都仍在 `NotificationService` 内部。
pub(crate) trait OrchestratorNotifier: Send + Sync {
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
pub(crate) fn trigger_with_default_source(
    notifier: &dyn OrchestratorNotifier,
    mut request: NotificationRequest,
    default_source: &str,
) -> std::result::Result<NotificationTriggerResult, String> {
    if request.source.is_none() {
        request.source = Some(default_source.to_string());
    }
    notifier.trigger(request)
}

/// [`OrchestratorNotifier`] 的 Tauri 实现。
pub(crate) struct TauriNotifier {
    app: AppHandle,
    notifications: Arc<NotificationService>,
    settings: Arc<SettingsService>,
}

impl TauriNotifier {
    pub(crate) fn new(
        app: AppHandle,
        notifications: Arc<NotificationService>,
        settings: Arc<SettingsService>,
    ) -> Self {
        Self {
            app,
            notifications,
            settings,
        }
    }
}

impl OrchestratorNotifier for TauriNotifier {
    fn trigger(
        &self,
        request: NotificationRequest,
    ) -> std::result::Result<NotificationTriggerResult, String> {
        self.notifications
            .trigger(&self.app, &self.settings, request)
    }

    fn turn_end(
        &self,
        session_id: &str,
        turn_seq: u64,
        summary: Option<&str>,
        group_key: Option<String>,
    ) {
        self.notifications.notify_turn_end(
            &self.app,
            &self.settings,
            session_id,
            turn_seq,
            summary,
            group_key,
        );
    }

    fn waiting_input(&self, session_id: &str, group_key: Option<String>) {
        self.notifications
            .notify_waiting_input(&self.app, &self.settings, session_id, group_key);
    }

    fn error(&self, session_id: &str, error_type: Option<&str>, group_key: Option<String>) {
        self.notifications.notify_error(
            &self.app,
            &self.settings,
            session_id,
            error_type,
            group_key,
        );
    }

    fn session_exited(&self, session_id: &str, exit_code: i32, group_key: Option<String>) {
        self.notifications.notify_session_exited(
            &self.app,
            &self.settings,
            session_id,
            exit_code,
            group_key,
        );
    }

    fn slow_tool(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: Option<&str>,
        seconds: u64,
        group_key: Option<String>,
    ) {
        self.notifications.notify_slow_tool(
            &self.app,
            &self.settings,
            session_id,
            tool_name,
            tool_use_id,
            seconds,
            group_key,
        );
    }
}

// ============ LateServices（阶段 2.3） ============

/// 惰性服务解析器：每次 [`Late::get`] 都现查一次，**不缓存**结果——尤其不缓存「缺失」。
///
/// 替代 `app_handle.try_state::<Arc<T>>()`：有些服务在 `setup` 期间甚至更晚才 manage，
/// 编排器 `start()` 时可能还拿不到；一次性解析或缓存 `None` 都会改变初始化顺序下的行为。
/// 拿不到时的回退（如 `McpHubService` 自建一份）仍由调用点在调用那一刻决定。
pub(crate) struct Late<T: Send + Sync + 'static> {
    resolve: Arc<dyn Fn() -> Option<Arc<T>> + Send + Sync>,
}

impl<T: Send + Sync + 'static> Clone for Late<T> {
    fn clone(&self) -> Self {
        Self {
            resolve: self.resolve.clone(),
        }
    }
}

impl<T: Send + Sync + 'static> Late<T> {
    pub(crate) fn new(resolve: impl Fn() -> Option<Arc<T>> + Send + Sync + 'static) -> Self {
        Self {
            resolve: Arc::new(resolve),
        }
    }

    /// 从 Tauri 托管状态解析（`try_state::<Arc<T>>`），每次调用现查。
    pub(crate) fn from_tauri(app: &AppHandle) -> Self {
        let app = app.clone();
        Self::new(move || {
            app.try_state::<Arc<T>>()
                .map(|shared| shared.inner().clone())
        })
    }

    pub(crate) fn get(&self) -> Option<Arc<T>> {
        (self.resolve)()
    }
}

/// 编排器经 `try_state` 取用的全部服务（browser 的 `BrowserTabManager` 除外，归 2.5）。
#[derive(Clone)]
pub(crate) struct LateServices {
    pub(crate) workflow: Late<cc_panes_core::services::WorkflowService>,
    pub(crate) bots: Late<crate::services::BotService>,
    pub(crate) acp_chat: Late<crate::services::AcpChatService>,
    pub(crate) bot_mesh: Late<crate::services::BotMeshService>,
    pub(crate) transfer: Late<cc_panes_core::services::TransferService>,
    pub(crate) device_tokens: Late<cc_panes_core::services::DeviceTokenService>,
    pub(crate) github_cli: Late<cc_panes_core::services::github_cli::GithubCliService>,
    pub(crate) cursor_bridge_hub: Late<CursorBridgeHub>,
    pub(crate) notify_popup: Late<crate::services::NotifyPopupService>,
    pub(crate) heavy_job_gate: Late<crate::services::HeavyJobGateState>,
    pub(crate) heavy_command_recorder: Late<crate::services::HeavyCommandRecorder>,
    pub(crate) session_index: Late<cc_panes_core::services::SessionIndexService>,
    pub(crate) mcp_hub: Late<cc_panes_core::services::McpHubService>,
}

impl LateServices {
    pub(crate) fn from_tauri(app: &AppHandle) -> Self {
        Self {
            workflow: Late::from_tauri(app),
            bots: Late::from_tauri(app),
            acp_chat: Late::from_tauri(app),
            bot_mesh: Late::from_tauri(app),
            transfer: Late::from_tauri(app),
            device_tokens: Late::from_tauri(app),
            github_cli: Late::from_tauri(app),
            cursor_bridge_hub: Late::from_tauri(app),
            notify_popup: Late::from_tauri(app),
            heavy_job_gate: Late::from_tauri(app),
            heavy_command_recorder: Late::from_tauri(app),
            session_index: Late::from_tauri(app),
            mcp_hub: Late::from_tauri(app),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::github_tools::{confirm_merge_with_user, GhMergeConfirmEvent};
    use super::super::test_support::*;
    use super::*;

    fn query(event: &'static str, on_emit_error: OnEmitError) -> FrontendQuery<'static> {
        FrontendQuery {
            event,
            target: None,
            request_id: "req-1".to_string(),
            timeout: std::time::Duration::from_secs(5),
            on_emit_error,
        }
    }

    fn payload() -> OrchestratorQueryEvent {
        OrchestratorQueryEvent {
            request_id: "req-1".to_string(),
        }
    }

    #[test]
    fn event_names_are_the_frontend_contract() {
        // 前端 `listen(...)` 的字面量；改名 = 静默断链。
        assert_eq!(events::LAUNCH_TASK, "orchestrator-launch-task");
        assert_eq!(events::OPEN_FOLDER, "orchestrator-open-folder");
        assert_eq!(events::OPEN_FILE, "orchestrator-open-file");
        assert_eq!(events::CLOSE_FILE, "orchestrator-close-file");
        assert_eq!(events::QUERY_OPEN_FILES, "orchestrator-query-open-files");
        assert_eq!(events::QUERY_PANES, "orchestrator-query-panes");
        assert_eq!(events::CONFIRM_GH_MERGE, "orchestrator-confirm-gh-merge");
        assert_eq!(events::AI_PANEL_CHANGED, "ai-panel-changed");
        assert_eq!(events::STATUS_CHANGED, "orchestrator-status-changed");
        assert_eq!(events::WORKFLOW_CHANGED, "workflow-changed");
        assert_eq!(events::HISTORY_UPDATED, "history-updated");
        assert_eq!(events::PLAN_RECORDED, "plan-recorded");
        assert_eq!(events::SESSION_LAST_PROMPT, "session-last-prompt");
        assert_eq!(events::BOTS_CHANGED, "bots-changed");
        assert_eq!(events::MAIN_WINDOW, "main");
        // 旧的公开别名仍指向同一值。
        assert_eq!(ORCHESTRATOR_STATUS_CHANGED_EVENT, events::STATUS_CHANGED);
        assert_eq!(
            workflow_tools::WORKFLOW_CHANGED_EVENT,
            events::WORKFLOW_CHANGED
        );
        assert_eq!(tab_messaging::PANES_QUERY_EVENT, events::QUERY_PANES);
    }

    #[test]
    fn emit_serializes_struct_fields_in_declaration_order() {
        let ui = RecordingUi::new();
        let dyn_ui: &dyn OrchestratorUi = &ui;
        dyn_ui
            .emit(
                events::OPEN_FILE,
                &OrchestratorOpenFileEvent {
                    file_path: "/p/a.rs".into(),
                    project_path: "/p".into(),
                    title: "a.rs".into(),
                    caller_session_id: None,
                },
            )
            .unwrap();
        let emitted = ui.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].event, events::OPEN_FILE);
        assert_eq!(emitted[0].target, None);
        // 与 Tauri `emit(&struct)` 内部 `serde_json::to_string` 的输出逐字节一致。
        assert_eq!(
            emitted[0].payload_json,
            serde_json::to_string(&OrchestratorOpenFileEvent {
                file_path: "/p/a.rs".into(),
                project_path: "/p".into(),
                title: "a.rs".into(),
                caller_session_id: None,
            })
            .unwrap()
        );
    }

    #[tokio::test]
    async fn query_registers_pending_before_emit_and_returns_reply() {
        let ui = RecordingUi::new();
        ui.reply_with("{\"files\":[]}");
        let dyn_ui: &dyn OrchestratorUi = &ui;
        let reply = dyn_ui
            .query_frontend(
                query(events::QUERY_OPEN_FILES, OnEmitError::KeepWaiting),
                &payload(),
            )
            .await
            .unwrap();
        assert_eq!(reply, "{\"files\":[]}");
        let emitted = ui.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].event, events::QUERY_OPEN_FILES);
        assert_eq!(emitted[0].payload_json, "{\"requestId\":\"req-1\"}");
        // emit 发生时 pending 里已经有这个 request_id（前端可能在 emit 返回前应答）。
        assert_eq!(emitted[0].pending_at_emit, vec!["req-1".to_string()]);
        assert!(ui.pending_ids().is_empty(), "应答后 pending 已被取走");
    }

    #[tokio::test(start_paused = true)]
    async fn query_times_out_cleans_up_and_drops_late_reply() {
        let ui = RecordingUi::new();
        let dyn_ui: &dyn OrchestratorUi = &ui;
        let started = tokio::time::Instant::now();
        let result = dyn_ui
            .query_frontend(
                query(events::QUERY_PANES, OnEmitError::KeepWaiting),
                &payload(),
            )
            .await;
        assert!(matches!(result, Err(FrontendQueryError::Timeout)));
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
        assert!(ui.pending_ids().is_empty(), "超时必须清理 pending");
        // 迟到的应答找不到 pending，被静默丢弃。
        assert!(!deliver_frontend_reply(
            ui.pending_queries(),
            "req-1",
            "late".into()
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn emit_failure_keep_waiting_still_waits_full_timeout() {
        let ui = RecordingUi::new();
        ui.fail_emits("webview gone");
        let dyn_ui: &dyn OrchestratorUi = &ui;
        let started = tokio::time::Instant::now();
        let result = dyn_ui
            .query_frontend(
                query(events::QUERY_OPEN_FILES, OnEmitError::KeepWaiting),
                &payload(),
            )
            .await;
        assert!(matches!(result, Err(FrontendQueryError::Timeout)));
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
        assert!(ui.pending_ids().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn emit_failure_abort_cleans_up_immediately() {
        let ui = RecordingUi::new();
        ui.fail_emits("webview gone");
        let dyn_ui: &dyn OrchestratorUi = &ui;
        let started = tokio::time::Instant::now();
        let mut spec = query(events::CONFIRM_GH_MERGE, OnEmitError::Abort);
        spec.target = Some(events::MAIN_WINDOW);
        let result = dyn_ui.query_frontend(spec, &payload()).await;
        match result {
            Err(FrontendQueryError::Emit(error)) => assert_eq!(error, "webview gone"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(started.elapsed(), std::time::Duration::ZERO);
        assert!(ui.pending_ids().is_empty(), "发送失败必须清理 pending");
        let emitted = ui.emitted();
        assert_eq!(emitted[0].target.as_deref(), Some("main"));
        assert_eq!(emitted[0].pending_at_emit, vec!["req-1".to_string()]);
    }

    #[tokio::test]
    async fn query_reports_closed_channel_when_sender_dropped() {
        let ui = RecordingUi::new();
        ui.drop_pending_on_emit();
        let dyn_ui: &dyn OrchestratorUi = &ui;
        let result = dyn_ui
            .query_frontend(
                query(events::QUERY_PANES, OnEmitError::KeepWaiting),
                &payload(),
            )
            .await;
        assert!(matches!(result, Err(FrontendQueryError::Closed(_))));
    }

    #[test]
    fn deliver_reply_takes_first_responder_only() {
        let pending: PendingQueryMap = Arc::new(Mutex::new(HashMap::new()));
        let (tx, mut rx) = tokio::sync::oneshot::channel::<String>();
        pending.lock().unwrap().insert("r".into(), tx);
        assert!(deliver_frontend_reply(&pending, "r", "first".into()));
        assert!(!deliver_frontend_reply(&pending, "r", "second".into()));
        assert_eq!(rx.try_recv().unwrap(), "first");
    }

    fn launch_event() -> OrchestratorLaunchEvent {
        OrchestratorLaunchEvent {
            task_id: "t".into(),
            session_id: "s".into(),
            project_path: "/p".into(),
            launch_cwd: None,
            project_id: "pid".into(),
            workspace_name: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: None,
            launch_profile_id: None,
            workspace_path: None,
            title: Some("T".into()),
            resume_id: None,
            pane_id: None,
            layout_id: None,
            layout_name: None,
            tab_id: Some("tab".into()),
            terminal_pane_id: Some("tp".into()),
            cli_tool: Some("claude".into()),
            runtime_kind: "local".into(),
            runtime_source: "default".into(),
            notice: None,
            wsl: None,
            ssh: None,
            placement: None,
            parent_session_id: None,
        }
    }

    #[test]
    fn announce_launch_emits_launch_task_event_with_contract_keys() {
        let ui = RecordingUi::new();
        let event = launch_event();
        (&ui as &dyn OrchestratorUi)
            .announce_launch(&event)
            .unwrap();
        let emitted = ui.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].event, "orchestrator-launch-task");
        assert_eq!(emitted[0].target, None);
        // 键名与顺序（前端 OrchestratorLaunchEvent 类型）；None 的 skip 字段不出现。
        assert_eq!(
            emitted[0].payload_json,
            "{\"taskId\":\"t\",\"sessionId\":\"s\",\"projectPath\":\"/p\",\"projectId\":\"pid\",\
             \"workspaceName\":null,\"providerId\":null,\"providerSelection\":null,\
             \"workspacePath\":null,\"title\":\"T\",\"resumeId\":null,\"paneId\":null,\
             \"layoutId\":null,\"layoutName\":null,\"tabId\":\"tab\",\"terminalPaneId\":\"tp\",\
             \"cliTool\":\"claude\",\"runtimeKind\":\"local\",\"runtimeSource\":\"default\",\
             \"notice\":null,\"wsl\":null,\"ssh\":null}"
        );
    }

    // ============ P0.4 事件契约：经端口发出的各 emit 点 ============

    #[test]
    fn status_change_emits_snapshot_after_update() {
        let ui = RecordingUi::new();
        let status = Arc::new(Mutex::new(OrchestratorStatus::default()));
        update_orchestrator_status(&status, &ui, |current| current.mark_ready(4242));
        let emitted = ui.emitted();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].event, "orchestrator-status-changed");
        let expected = status.lock().unwrap().clone();
        assert_eq!(
            emitted[0].payload_json,
            serde_json::to_string(&expected).unwrap()
        );
        assert_eq!(emitted[0].payload()["port"], 4242);
    }

    #[test]
    fn status_change_emit_failure_is_swallowed() {
        let ui = RecordingUi::new();
        ui.fail_emits("boom");
        let status = Arc::new(Mutex::new(OrchestratorStatus::default()));
        update_orchestrator_status(&status, &ui, |current| current.mark_ready(1));
        assert_eq!(status.lock().unwrap().port, Some(1), "状态照常更新");
    }

    #[test]
    fn file_events_payload_shapes() {
        let ui = RecordingUi::new();
        let dyn_ui: &dyn OrchestratorUi = &ui;
        dyn_ui
            .emit(
                events::OPEN_FOLDER,
                &OrchestratorOpenFolderEvent { path: "/p".into() },
            )
            .unwrap();
        dyn_ui
            .emit(
                events::CLOSE_FILE,
                &OrchestratorCloseFileEvent {
                    file_path: "/p/a".into(),
                },
            )
            .unwrap();
        dyn_ui
            .emit(
                events::OPEN_FILE,
                &OrchestratorOpenFileEvent {
                    file_path: "/p/a".into(),
                    project_path: "/p".into(),
                    title: "a".into(),
                    caller_session_id: Some("s1".into()),
                },
            )
            .unwrap();
        let emitted = ui.emitted();
        assert_eq!(emitted[0].payload_json, r#"{"path":"/p"}"#);
        assert_eq!(emitted[1].payload_json, r#"{"filePath":"/p/a"}"#);
        assert_eq!(
            emitted[2].payload_json,
            r#"{"filePath":"/p/a","projectPath":"/p","title":"a","callerSessionId":"s1"}"#
        );
    }

    #[tokio::test]
    async fn list_open_files_round_trip_returns_frontend_payload() {
        let ui = RecordingUi::new();
        ui.reply_with(r#"{"files":["a"]}"#);
        assert_eq!(query_open_files(&ui).await, r#"{"files":["a"]}"#);
        let emitted = ui.emitted();
        assert_eq!(emitted[0].event, "orchestrator-query-open-files");
        let request_id = emitted[0].payload()["requestId"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(emitted[0].pending_at_emit, vec![request_id]);
        assert!(ui.pending_ids().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn list_open_files_times_out_after_5s_even_if_emit_fails() {
        let ui = RecordingUi::new();
        ui.fail_emits("no webview");
        let started = tokio::time::Instant::now();
        assert_eq!(
            query_open_files(&ui).await,
            "错误: 查询超时（5秒），前端未响应"
        );
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
        assert!(ui.pending_ids().is_empty());
    }

    #[tokio::test]
    async fn list_open_files_reports_closed_channel() {
        let ui = RecordingUi::new();
        ui.drop_pending_on_emit();
        assert_eq!(query_open_files(&ui).await, "错误: 前端响应通道已关闭");
    }

    #[tokio::test(start_paused = true)]
    async fn panes_query_keeps_old_timeout_message_and_cleans_up() {
        let ui = RecordingUi::new();
        let started = tokio::time::Instant::now();
        let result = tab_messaging::query_frontend(
            &ui,
            tab_messaging::PANES_QUERY_EVENT,
            tab_messaging::PANES_QUERY_TIMEOUT,
        )
        .await;
        assert_eq!(result, Err("错误: 查询超时（5秒），前端未响应".to_string()));
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
        assert!(ui.pending_ids().is_empty());
        let emitted = ui.emitted();
        assert_eq!(emitted[0].event, "orchestrator-query-panes");
        assert_eq!(emitted[0].pending_at_emit.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn plan_reconcile_panes_query_aborts_on_emit_failure() {
        let ui = RecordingUi::new();
        ui.fail_emits("no webview");
        let started = tokio::time::Instant::now();
        assert!(query_frontend_panes(&ui).await.is_none());
        assert_eq!(started.elapsed(), std::time::Duration::ZERO, "不等超时");
        assert!(ui.pending_ids().is_empty());
        assert_eq!(ui.emitted()[0].event, "orchestrator-query-panes");
    }

    #[tokio::test(start_paused = true)]
    async fn plan_reconcile_panes_query_parses_reply_and_times_out_at_5s() {
        let ui = RecordingUi::new();
        ui.reply_with(r#"{"panes":[]}"#);
        assert_eq!(
            query_frontend_panes(&ui).await,
            Some(serde_json::json!({ "panes": [] }))
        );

        let silent = RecordingUi::new();
        let started = tokio::time::Instant::now();
        assert!(query_frontend_panes(&silent).await.is_none());
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
        assert!(silent.pending_ids().is_empty());
    }

    fn panel() -> AiPanel {
        AiPanel {
            panel_id: "p1".into(),
            title: "T".into(),
            format: AiPanelFormat::Markdown,
            content: "c".into(),
            driver_name: "d".into(),
            updated_at: "now".into(),
        }
    }

    #[tokio::test]
    async fn ai_panel_change_carries_delivery_id_and_reads_receipt() {
        let ui = RecordingUi::new();
        ui.reply_with(r#"{"delivery":"shown"}"#);
        let (delivery, _) =
            emit_ai_panel_change_and_await_delivery(&ui, "open", &panel(), AiPanelDisplay::Dock)
                .await;
        assert_eq!(delivery, "shown");
        let emitted = ui.emitted();
        assert_eq!(emitted[0].event, "ai-panel-changed");
        let payload = emitted[0].payload();
        let delivery_id = payload["deliveryId"].as_str().unwrap().to_string();
        assert_eq!(emitted[0].pending_at_emit, vec![delivery_id]);
        assert_eq!(payload["operation"], "open");
        assert_eq!(payload["panelId"], "p1");
        assert_eq!(payload["display"], "dock");
        assert_eq!(payload["panel"]["panelId"], "p1");
        assert!(ui.pending_ids().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn ai_panel_change_unknown_on_emit_failure_or_timeout() {
        let failing = RecordingUi::new();
        failing.fail_emits("x");
        let (delivery, _) = emit_ai_panel_change_and_await_delivery(
            &failing,
            "update",
            &panel(),
            AiPanelDisplay::Auto,
        )
        .await;
        assert_eq!(delivery, "unknown");
        assert!(failing.pending_ids().is_empty());

        let silent = RecordingUi::new();
        let started = tokio::time::Instant::now();
        let (delivery, _) = emit_ai_panel_change_and_await_delivery(
            &silent,
            "open",
            &panel(),
            AiPanelDisplay::Auto,
        )
        .await;
        assert_eq!(delivery, "unknown");
        assert_eq!(
            started.elapsed(),
            std::time::Duration::from_millis(AI_PANEL_DELIVERY_TIMEOUT_MS)
        );
        assert!(silent.pending_ids().is_empty());
    }

    fn merge_event() -> GhMergeConfirmEvent {
        GhMergeConfirmEvent {
            request_id: "merge-1".into(),
            project_path: "/p".into(),
            number: 7,
            title: "t".into(),
            url: "u".into(),
            base_ref_name: "main".into(),
            head_ref_name: "f".into(),
            method: cc_panes_core::services::github_cli::MergeMethod::Squash,
        }
    }

    #[tokio::test]
    async fn gh_merge_confirm_goes_to_main_window_with_event_request_id() {
        let ui = RecordingUi::new();
        ui.reply_with(r#"{"approved":true}"#);
        assert_eq!(confirm_merge_with_user(&ui, &merge_event()).await, Ok(()));
        let emitted = ui.emitted();
        assert_eq!(emitted[0].event, "orchestrator-confirm-gh-merge");
        assert_eq!(emitted[0].target.as_deref(), Some("main"));
        assert_eq!(emitted[0].pending_at_emit, vec!["merge-1".to_string()]);
        assert_eq!(
            emitted[0].payload_json,
            r#"{"requestId":"merge-1","projectPath":"/p","number":7,"title":"t","url":"u","baseRefName":"main","headRefName":"f","method":"squash"}"#
        );

        let denied = RecordingUi::new();
        denied.reply_with(r#"{"approved":false}"#);
        assert_eq!(
            confirm_merge_with_user(&denied, &merge_event()).await,
            Err("用户拒绝了合并".to_string())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn gh_merge_confirm_failure_paths_clean_up() {
        let failing = RecordingUi::new();
        failing.fail_emits("gone");
        assert_eq!(
            confirm_merge_with_user(&failing, &merge_event()).await,
            Err("无法向用户请求合并确认，已拒绝合并: gone".to_string())
        );
        assert!(failing.pending_ids().is_empty());

        let silent = RecordingUi::new();
        let started = tokio::time::Instant::now();
        assert_eq!(
            confirm_merge_with_user(&silent, &merge_event()).await,
            Err("等待用户确认超时，已拒绝合并".to_string())
        );
        assert_eq!(started.elapsed(), std::time::Duration::from_secs(180));
        assert!(silent.pending_ids().is_empty());
    }

    #[test]
    fn small_event_payloads() {
        let ui = RecordingUi::new();
        workflow_tools::emit_workflow_changed(&ui, "wf-1");
        emit_last_prompt(&ui, "pty-1", "hello");
        bot_tools::emit_bots_changed(&ui);
        let emitted = ui.emitted();
        assert_eq!(emitted[0].event, "workflow-changed");
        assert_eq!(emitted[0].payload_json, r#"{"id":"wf-1"}"#);
        assert_eq!(emitted[1].event, "session-last-prompt");
        assert_eq!(
            emitted[1].payload_json,
            r#"{"prompt":"hello","ptySessionId":"pty-1"}"#
        );
        assert_eq!(emitted[2].event, "bots-changed");
        assert_eq!(emitted[2].payload_json, "null");
    }

    #[test]
    fn history_updated_payloads() {
        let started: SessionStartedRequest = serde_json::from_value(serde_json::json!({
            "launchId": "l", "ptySessionId": "p", "resumeSessionId": "r",
            "cliTool": "claude", "runtimeKind": "local"
        }))
        .unwrap();
        assert_eq!(
            session_started_history_payload(5, &started),
            serde_json::json!({
                "source": "session-started", "recordId": 5, "launchId": "l",
                "ptySessionId": "p", "resumeSessionId": "r", "resumeSource": "hook"
            })
        );
        let cleared: SessionIdentityClearedRequest = serde_json::from_value(serde_json::json!({
            "launchId": "l", "ptySessionId": "p", "oldResumeSessionId": "o"
        }))
        .unwrap();
        assert_eq!(
            session_identity_cleared_history_payload(5, &cleared),
            serde_json::json!({
                "source": "session-clear", "recordId": 5, "launchId": "l",
                "ptySessionId": "p", "oldResumeSessionId": "o", "resumeSessionId": null
            })
        );
    }

    #[test]
    fn ccchan_say_goes_through_port_with_normalized_text() {
        let ui = RecordingUi::new();
        let result = emit_ccchan_say(&ui, "  hi  ", None).unwrap();
        assert_eq!(
            result,
            serde_json::json!({ "success": true, "text": "hi", "durationMs": 5_400 })
        );
        assert_eq!(
            *ui.ccchan_says.lock().unwrap(),
            vec![("hi".to_string(), 5_400)]
        );

        let failing = RecordingUi::new();
        failing.fail_emits("window gone");
        assert_eq!(
            emit_ccchan_say(&failing, "hi", Some(1)),
            Err("Failed to deliver ccchan message: window gone".to_string())
        );
        assert!(emit_ccchan_say(&failing, "   ", None).is_err());
    }

    // ============ OrchestratorNotifier（2.2） ============

    fn notification(source: Option<&str>) -> NotificationRequest {
        let mut value = serde_json::json!({ "kind": "turn_end", "title": "done" });
        if let Some(source) = source {
            value["source"] = serde_json::Value::from(source);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn mcp_trigger_defaults_source_to_mcp_and_keeps_explicit_source() {
        let notifier = RecordingNotifier::default();
        assert_eq!(
            mcp_trigger_notification(&notifier, notification(None)),
            r#"{"sent":true,"skipped":false,"reason":null}"#
        );
        mcp_trigger_notification(&notifier, notification(Some("codex")));
        assert_eq!(
            *notifier.calls.lock().unwrap(),
            vec![
                NotifierCall::Trigger {
                    kind: "turn_end".into(),
                    source: Some("mcp".into())
                },
                NotifierCall::Trigger {
                    kind: "turn_end".into(),
                    source: Some("codex".into())
                },
            ]
        );
    }

    #[test]
    fn mcp_trigger_returns_error_text() {
        let notifier = RecordingNotifier::default();
        *notifier.trigger_error.lock().unwrap() = Some("title is required".into());
        assert_eq!(
            mcp_trigger_notification(&notifier, notification(None)),
            "错误: title is required"
        );
    }

    #[test]
    fn rest_trigger_defaults_source_to_api_and_propagates_error() {
        let notifier = RecordingNotifier::default();
        let result = trigger_with_default_source(&notifier, notification(None), "api").unwrap();
        assert!(result.sent);
        *notifier.trigger_error.lock().unwrap() = Some("bad".into());
        assert_eq!(
            trigger_with_default_source(&notifier, notification(Some("hook")), "api").unwrap_err(),
            "bad"
        );
        assert_eq!(
            *notifier.calls.lock().unwrap(),
            vec![
                NotifierCall::Trigger {
                    kind: "turn_end".into(),
                    source: Some("api".into())
                },
                NotifierCall::Trigger {
                    kind: "turn_end".into(),
                    source: Some("hook".into())
                },
            ]
        );
    }

    // ============ LateServices（2.3） ============

    /// 模拟 Tauri 托管表：`manage` 之前查不到，之后查得到。
    fn slot<T: Send + Sync + 'static>() -> (Arc<Mutex<Option<Arc<T>>>>, Late<T>) {
        let slot: Arc<Mutex<Option<Arc<T>>>> = Arc::new(Mutex::new(None));
        let calls = slot.clone();
        (slot, Late::new(move || calls.lock().unwrap().clone()))
    }

    #[test]
    fn late_service_resolves_after_later_registration() {
        let (slot, late) = slot::<String>();
        assert!(late.get().is_none(), "尚未注册");
        let cloned = late.clone();
        *slot.lock().unwrap() = Some(Arc::new("hub".to_string()));
        // 之前的 None 没被缓存；克隆出去的解析器（如 listener 闭包里那份）也看得到。
        assert_eq!(late.get().as_deref().map(String::as_str), Some("hub"));
        assert_eq!(cloned.get().as_deref().map(String::as_str), Some("hub"));
    }

    #[test]
    fn late_service_persistently_missing_resolves_every_call() {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = count.clone();
        let late: Late<String> = Late::new(move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        });
        // 构造时不解析。
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
        for _ in 0..3 {
            assert!(late.get().is_none());
        }
        assert_eq!(
            count.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "每次现查"
        );
    }

    #[test]
    fn late_service_fallback_is_per_call_and_not_cached() {
        // McpHubService / CursorBridgeHub / HeavyJobGateState 的调用点模式：
        // `late.get().unwrap_or_else(|| 自建)`。缺失时的自建品不能顶替之后注册的正品。
        let (slot, late) = slot::<String>();
        let first = late.get().unwrap_or_else(|| Arc::new("fallback".into()));
        assert_eq!(first.as_str(), "fallback");
        let shared = Arc::new("managed".to_string());
        *slot.lock().unwrap() = Some(shared.clone());
        let second = late.get().unwrap_or_else(|| Arc::new("fallback".into()));
        assert!(Arc::ptr_eq(&second, &shared), "注册后拿到托管的同一份");
        // 注销（理论上不会发生）后又回到回退，而不是记住上次的值。
        *slot.lock().unwrap() = None;
        assert!(late.get().is_none());
    }
}
