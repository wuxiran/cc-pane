//! crate 端口的 daemon 实现（docs/123 §8.4.1 字段表，S8b-1）。
//!
//! | 端口 | 实现 | S8b-1 的行为 |
//! |---|---|---|
//! | `OrchestratorUi` | [`DaemonUi`] | 事件 → control 下行 `orchestratorEvent`（桌面按白名单转发前端）；**不应答往返查询**（`answers_queries = false`，`query_frontend` 立即降级）；ccchan 的同步兜底为 `DESKTOP_NOT_RUNNING`，REST 和 MCP 都通过异步 UI 工具端口转发 |
//! | `OrchestratorNotifier` | [`DaemonNotifier`] | `trigger` 回 `NOT_YET_IN_DAEMON_HOST`；跃迁通知只记 debug（U5：S9 之前不投递） |
//! | `LaunchSessionBackend` | [`DaemonSessionBackend`] | 终端读写走本进程的 `InProcessTerminalBackend`；建会话 `NOT_YET_IN_DAEMON_HOST`（S9） |
//! | `BrowserControl` | [`UnavailableBrowserControl`] | 一律 `DESKTOP_NOT_RUNNING`（浏览器工具在 D 里，daemon 上根本调不到，这是兜底） |
//! | `WorkbenchEnvironment` | [`DaemonWorkbenchEnvironment`] | 实时状态读本进程终端；会话上下文（只有 hook 写入用）缺省 |

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use cc_panes_core::events::EventEmitter;
use cc_panes_core::models::CreateSessionRequest;
use cc_panes_core::services::session_launch::{
    CreatedTerminalSession, LaunchHistoryBackfill, LaunchHistoryBackfillRequest,
    LaunchSessionBackend, TerminalBackendKind,
};
use cc_panes_core::services::workbench::state::LiveSessionStatus;
use cc_panes_core::services::workbench::{SessionContext, WorkbenchEnvironment};
use cc_panes_core::services::{LaunchHistoryService, TerminalBackend};
use cc_panes_core::utils::{AppError, AppResult};
use cc_panes_orchestrator::browser::{BrowserDomSnapshot, BrowserTabInfo};
use cc_panes_orchestrator::notification::{NotificationRequest, NotificationTriggerResult};
use cc_panes_orchestrator::service::browser_control::{BrowserControl, BrowserFuture};
use cc_panes_orchestrator::service::host_surface::{
    desktop_not_running_text, Unavailable, DESKTOP_NOT_RUNNING, NOT_YET_IN_DAEMON_HOST,
};
use cc_panes_orchestrator::service::ports::{
    OrchestratorNotifier, OrchestratorUi, PendingQueryMap,
};
use tracing::debug;

// ============ OrchestratorUi ============

/// daemon 的 UI 端口：没有前端，事件经 control 通道交给桌面。
pub struct DaemonUi {
    events: Arc<dyn EventEmitter>,
    /// 永远是空的：`answers_queries = false`，`query_frontend` 在登记之前就返回。
    pending: PendingQueryMap,
}

impl DaemonUi {
    pub fn new(events: Arc<dyn EventEmitter>) -> Self {
        Self {
            events,
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn publish(&self, event: &str, payload_json: String) -> Result<(), String> {
        let payload: serde_json::Value =
            serde_json::from_str(&payload_json).map_err(|error| format!("JSON error: {error}"))?;
        self.events
            .emit(event, payload)
            .map_err(|error| error.to_string())
    }
}

impl OrchestratorUi for DaemonUi {
    fn emit_json(&self, event: &str, payload_json: String) -> Result<(), String> {
        self.publish(event, payload_json)
    }

    /// 窗口定向在 control 下行里没有对应物：桌面按广播转给前端（§8.4.1）。
    fn emit_json_to(&self, _target: &str, event: &str, payload_json: String) -> Result<(), String> {
        self.publish(event, payload_json)
    }

    fn pending_queries(&self) -> &PendingQueryMap {
        &self.pending
    }

    fn ccchan_say(&self, _text: String, _duration_ms: u64) -> Result<(), String> {
        Err(desktop_not_running_text("ccchan_say"))
    }

    fn answers_queries(&self) -> bool {
        false
    }
}

// ============ OrchestratorNotifier ============

/// daemon 的通知端口：S9 之前不投递（U5）。
#[derive(Debug, Default, Clone, Copy)]
pub struct DaemonNotifier;

impl OrchestratorNotifier for DaemonNotifier {
    fn trigger(&self, _request: NotificationRequest) -> Result<NotificationTriggerResult, String> {
        Err(Unavailable::not_yet("S9").tool_error_text("trigger_notification"))
    }

    fn turn_end(
        &self,
        session_id: &str,
        turn_seq: u64,
        _summary: Option<&str>,
        _group_key: Option<String>,
    ) {
        debug!(
            session_id,
            turn_seq, "[orchestrator-term] turn-end notification not delivered (S9)"
        );
    }

    fn waiting_input(&self, session_id: &str, _group_key: Option<String>) {
        debug!(
            session_id,
            "[orchestrator-term] waiting-input notification not delivered (S9)"
        );
    }

    fn error(&self, session_id: &str, _error_type: Option<&str>, _group_key: Option<String>) {
        debug!(
            session_id,
            "[orchestrator-term] error notification not delivered (S9)"
        );
    }

    fn session_exited(&self, session_id: &str, exit_code: i32, _group_key: Option<String>) {
        debug!(
            session_id,
            exit_code, "[orchestrator-term] exit notification not delivered (S9)"
        );
    }

    fn slow_tool(
        &self,
        session_id: &str,
        tool_name: &str,
        _tool_use_id: Option<&str>,
        seconds: u64,
        _group_key: Option<String>,
    ) {
        debug!(
            session_id,
            tool_name, seconds, "[orchestrator-term] slow-tool notification not delivered (S9)"
        );
    }
}

// ============ LaunchSessionBackend ============

/// 终端操作走本进程的后端；建会话要等 S9 的 `LaunchEnvironment`。
pub struct DaemonSessionBackend {
    backend: Arc<dyn TerminalBackend>,
}

impl DaemonSessionBackend {
    pub fn new(backend: Arc<dyn TerminalBackend>) -> Self {
        Self { backend }
    }
}

impl LaunchHistoryBackfill for DaemonSessionBackend {
    fn spawn_launch_history_backfill(
        &self,
        _launch_history_service: Arc<LaunchHistoryService>,
        _request: LaunchHistoryBackfillRequest,
    ) {
        // S9：只有建会话会走到这里，而 daemon 在 S9 之前不建会话。
    }
}

impl LaunchSessionBackend for DaemonSessionBackend {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.backend.clone()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        TerminalBackendKind::InProcess
    }

    fn create_session(&self, _request: CreateSessionRequest) -> AppResult<CreatedTerminalSession> {
        Err(AppError::coded(
            NOT_YET_IN_DAEMON_HOST,
            "the daemon is the orchestration host but cannot create sessions yet (route B S9)",
        ))
    }
}

// ============ BrowserControl ============

/// 内置浏览器在桌面进程里；daemon 上一律 `DESKTOP_NOT_RUNNING`。
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableBrowserControl;

fn no_browser<T>() -> AppResult<T> {
    Err(AppError::coded(
        DESKTOP_NOT_RUNNING,
        "the built-in browser lives in the desktop app, which this host cannot reach",
    ))
}

impl BrowserControl for UnavailableBrowserControl {
    fn contains(&self, _tab_id: &str) -> bool {
        false
    }

    fn ensure_background(&self, _tab_id: &str, _url: &str) -> AppResult<bool> {
        no_browser()
    }

    fn navigate(&self, _tab_id: &str, _url: &str) -> AppResult<()> {
        no_browser()
    }

    fn evaluate<'a>(&'a self, _tab_id: &'a str, _script: &'a str) -> BrowserFuture<'a, String> {
        Box::pin(async { no_browser() })
    }

    fn screenshot<'a>(
        &'a self,
        _tab_id: &'a str,
        _screenshots_dir: &'a std::path::Path,
    ) -> BrowserFuture<'a, std::path::PathBuf> {
        Box::pin(async { no_browser() })
    }

    fn click<'a>(&'a self, _tab_id: &'a str, _x: f64, _y: f64) -> BrowserFuture<'a, ()> {
        Box::pin(async { no_browser() })
    }

    fn list_tabs(&self) -> AppResult<Vec<BrowserTabInfo>> {
        no_browser()
    }

    fn snapshot<'a>(&'a self, _tab_id: &'a str) -> BrowserFuture<'a, BrowserDomSnapshot> {
        Box::pin(async { no_browser() })
    }

    fn click_element<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _element_id: u32,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { no_browser() })
    }

    fn fill<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _element_id: u32,
        _text: &'a str,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { no_browser() })
    }

    fn press_key<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _key: &'a str,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { no_browser() })
    }

    fn scroll<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _delta_x: f64,
        _delta_y: f64,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { no_browser() })
    }

    fn close(&self, _tab_id: &str) -> AppResult<()> {
        no_browser()
    }
}

// ============ WorkbenchEnvironment ============

/// 工作台的读：实时状态读本进程终端（会话就在 daemon 里）。会话上下文只有 hook 写入路径
/// （建任务 / 切段）用，S8b-1 不开放写入，缺省为「不是 agent 会话」。
pub struct DaemonWorkbenchEnvironment {
    backend: Arc<dyn TerminalBackend>,
}

impl DaemonWorkbenchEnvironment {
    pub fn new(backend: Arc<dyn TerminalBackend>) -> Self {
        Self { backend }
    }
}

impl WorkbenchEnvironment for DaemonWorkbenchEnvironment {
    fn session_context(&self, _session_id: &str) -> Option<SessionContext> {
        None
    }

    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus> {
        match self.backend.get_all_status() {
            Ok(statuses) => statuses
                .into_iter()
                .map(|info| {
                    (
                        info.session_id.clone(),
                        LiveSessionStatus {
                            status: info.status,
                            exit_code: info.exit_code,
                            updated_at_ms: info.updated_at,
                            tool_name: info.current_tool_name,
                        },
                    )
                })
                .collect(),
            Err(error) => {
                debug!(%error, "[orchestrator-term] live session status unavailable");
                HashMap::new()
            }
        }
    }
}
