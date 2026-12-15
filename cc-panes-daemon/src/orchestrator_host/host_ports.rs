//! crate 端口的 daemon 实现（docs/123 §8.4.1 字段表，S8b-1）。
//!
//! | 端口 | 实现 | S8b-1 的行为 |
//! |---|---|---|
//! | `OrchestratorUi` | [`DaemonUi`] | 事件 → control 下行 `orchestratorEvent`（桌面按白名单转发前端）；**不应答往返查询**（`answers_queries = false`，`query_frontend` 立即降级）；ccchan 的同步兜底为 `DESKTOP_NOT_RUNNING`，REST 和 MCP 都通过异步 UI 工具端口转发 |
//! | `LaunchSessionBackend` | [`DaemonSessionBackend`] | 终端读写走本进程的 `InProcessTerminalBackend`；建会话 `NOT_YET_IN_DAEMON_HOST`（S9） |
//! | `BrowserControl` | [`UnavailableBrowserControl`] | 一律 `DESKTOP_NOT_RUNNING`（浏览器工具在 D 里，daemon 上根本调不到，这是兜底） |

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use cc_panes_core::events::EventEmitter;
use cc_panes_core::models::CreateSessionRequest;
use cc_panes_core::services::session_launch::{
    CreatedTerminalSession, LaunchHistoryBackfill, LaunchHistoryBackfillRequest,
    LaunchSessionBackend, TerminalBackendKind,
};
use cc_panes_core::services::{LaunchHistoryService, TerminalBackend};
use cc_panes_core::utils::{AppError, AppResult};
use cc_panes_orchestrator::browser::{BrowserDomSnapshot, BrowserTabInfo};
use cc_panes_orchestrator::notification::{HookObservation, HOOK_OBSERVED};
use cc_panes_orchestrator::service::browser_control::{BrowserControl, BrowserFuture};
use cc_panes_orchestrator::service::host_surface::{
    desktop_not_running_text, DESKTOP_NOT_RUNNING, NOT_YET_IN_DAEMON_HOST,
};
use cc_panes_orchestrator::service::ports::{OrchestratorUi, PendingQueryMap};

// ============ OrchestratorUi ============

/// daemon 的 UI 端口：没有前端，事件经 control 通道交给桌面。
pub struct DaemonUi {
    control: Arc<crate::orchestrator_control::OrchestratorControl>,
    events: Arc<dyn EventEmitter>,
    /// 永远是空的：`answers_queries = false`，`query_frontend` 在登记之前就返回。
    pending: PendingQueryMap,
}

impl DaemonUi {
    pub fn new(
        events: Arc<dyn EventEmitter>,
        control: Arc<crate::orchestrator_control::OrchestratorControl>,
    ) -> Self {
        Self {
            control,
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
    fn observe_hook(
        &self,
        session_id: &str,
        event: &str,
        binding: Option<&str>,
        payload: &serde_json::Value,
    ) {
        let hook = HookObservation {
            session_id: session_id.to_owned(),
            event: event.to_owned(),
            task_binding_id: binding.map(str::to_owned),
            payload: payload.clone(),
        };
        if let Ok(value) = serde_json::to_value(hook) {
            self.control
                .providers()
                .host_event(HOOK_OBSERVED, value, false);
        }
    }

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
