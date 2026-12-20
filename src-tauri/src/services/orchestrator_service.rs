//! Orchestrator Service — HTTP API + MCP Server
//!
//! 提供 REST API 和 MCP Streamable HTTP 端点，让 PTY 中运行的 Claude 实例
//! 通过 HTTP/MCP 调用 CC-Panes 功能（创建标签、启动 Claude、注入 prompt）。
//!
//! 安全措施：
//! - 绑定 0.0.0.0（供本机与 WSL 访问）
//! - 随机 Bearer Token 认证
//! - 项目路径白名单校验
//! - 请求频率限制
//!
//! docs/123 S6 第三片起，`McpToolHandler`、宿主无关的工具、REST handler、`build_router`、
//! `AppState` 与端口定义在 `cc_panes_orchestrator::service`（这里 re-export）；本模块只留
//! 组合根（`OrchestratorService` / `start()`）、端口的 Tauri 实现、桌面工具与测试。

#[cfg(test)]
#[path = "orchestrator_service/app_state_tests.rs"]
mod app_state_tests;
#[cfg(test)]
#[path = "orchestrator_service/app_state_wiring_tests.rs"]
mod app_state_wiring_tests;
#[cfg(test)]
#[path = "orchestrator_service/collaboration/binding_tools_desktop_tests.rs"]
mod binding_tools_desktop_tests;
#[cfg(test)]
#[path = "orchestrator_service/collaboration/binding_tools_tests.rs"]
mod binding_tools_tests;
#[path = "orchestrator_service/bot_tools.rs"]
mod bot_tools;
#[path = "orchestrator_service/ui/browser_tools.rs"]
mod browser_tools;
#[path = "orchestrator_service/desktop_tools.rs"]
mod desktop_tools;
#[cfg(test)]
#[path = "orchestrator_service/collaboration/directives_desktop_tests.rs"]
mod directives_desktop_tests;
#[cfg(test)]
#[path = "orchestrator_service/dispatch/dispatch_desktop_tests.rs"]
mod dispatch_desktop_tests;
#[path = "orchestrator_service/dispatch_retry_client.rs"]
mod dispatch_retry_client;
#[cfg(test)]
#[path = "orchestrator_service/dispatch/dispatch_tools_tests.rs"]
mod dispatch_tools_tests;
#[path = "orchestrator_service/forwarded_tools.rs"]
mod forwarded_tools;
#[path = "orchestrator_service/host_coordinator.rs"]
pub(crate) mod host_coordinator;
#[cfg(test)]
#[path = "orchestrator_service/host_surface_desktop_tests.rs"]
mod host_surface_desktop_tests;
#[cfg(test)]
#[path = "orchestrator_service/session/launch_paths_tests.rs"]
mod launch_paths_tests;
#[cfg(test)]
#[path = "orchestrator_service/session/launch_ports_tests.rs"]
mod launch_ports_tests;
#[path = "orchestrator_service/lease.rs"]
mod lease;
#[path = "orchestrator_service/lifecycle.rs"]
mod lifecycle;
#[path = "orchestrator_service/mesh_tools.rs"]
mod mesh_tools;
#[path = "orchestrator_service/private_bridge.rs"]
pub(crate) mod private_bridge;
#[cfg(test)]
#[path = "orchestrator_service/collaboration/reports_desktop_tests.rs"]
mod reports_desktop_tests;
#[cfg(test)]
#[path = "orchestrator_service/admin/runner_tools_desktop_tests.rs"]
mod runner_tools_desktop_tests;
#[cfg(test)]
#[path = "orchestrator_service/session/status_wait_desktop_tests.rs"]
mod status_wait_desktop_tests;
#[cfg(test)]
#[path = "orchestrator_service/dispatch/task_status_desktop_tests.rs"]
mod task_status_desktop_tests;
#[path = "orchestrator_service/ui/tauri_browser_control.rs"]
mod tauri_browser_control;
#[cfg(test)]
#[path = "orchestrator_service/workflow_tools_desktop_tests.rs"]
mod workflow_tools_desktop_tests;
pub use cc_panes_orchestrator::service::ai_panel::*;
use cc_panes_orchestrator::service::browser_control::*;
use cc_panes_orchestrator::service::context::*;
use cc_panes_orchestrator::service::directives::*;
use cc_panes_orchestrator::service::launch_ports::*;
use cc_panes_orchestrator::service::reports::*;
use cc_panes_orchestrator::service::rest_hooks::*;
use cc_panes_orchestrator::service::status_wait::*;
use cc_panes_orchestrator::service::transport_router::*;
use cc_panes_orchestrator::service::*;
pub use cc_panes_orchestrator::service::{
    ApiError, AppState, LaunchTaskRequest, LaunchTaskResponse, OrchestratorCloseFileEvent,
    OrchestratorLaunchEvent, OrchestratorOpenFileEvent, OrchestratorOpenFolderEvent,
    OrchestratorQueryEvent, PendingDirective, PendingDirectiveMap, PendingReportMap,
    PendingWorkerReport, ProjectInfo, ProjectsResponse, StartLocks, TaskStatus,
};
// 只有测试（`use super::*`）用到的导入：被测实现自 docs/123 S6 第三片起在
// `cc_panes_orchestrator::service`，测试仍按原来的方式从本模块取名字。
#[cfg(test)]
use {
    crate::models::task_binding::CreateTaskBindingRequest,
    crate::models::task_binding::TaskBindingQueryResult,
    crate::models::task_binding::TaskBindingRole, crate::models::task_binding::TaskBindingStatus,
    crate::models::task_binding::UpdateTaskBindingRequest, crate::models::CliTool,
    crate::models::LaunchProfileDraft, crate::models::LaunchProviderSelection,
    crate::models::SshConnectionInfo, crate::models::WslLaunchInfo, axum::extract::Json,
    axum::extract::Request, axum::http, axum::http::HeaderMap, axum::http::StatusCode,
    axum::routing::get, axum::routing::post, axum::Router, browser_tools::*,
    cc_cli_adapters::CliToolRegistry, cc_cli_adapters::CORE_MCP_TOOLS,
    cc_memory::models::MemoryQuery, cc_panes_core::models::RunnerProfile,
    cc_panes_core::models::RunnerStartStatus, cc_panes_core::models::TaskDispatchEnvelope,
    cc_panes_core::models::TaskDispatchRequest,
    cc_panes_core::services::session_launch::registered_path_matches,
    cc_panes_core::services::terminal_service::KillReason,
    cc_panes_core::services::TaskDispatchService, cc_panes_core::utils::mint_birth_anchors,
    cc_panes_orchestrator::mcp::params_collaboration, cc_panes_orchestrator::mcp::params_dispatch,
    cc_panes_orchestrator::mcp::params_session, cc_panes_orchestrator::service::dispatch::*,
    cc_panes_orchestrator::service::files_panes::*, cc_panes_orchestrator::service::io_tools::*,
    cc_panes_orchestrator::service::launch::*,
    cc_panes_orchestrator::service::launch_profile_tools::*,
    cc_panes_orchestrator::service::launch_prompt::*,
    cc_panes_orchestrator::service::launch_runtime::*,
    cc_panes_orchestrator::service::launch_service::*,
    cc_panes_orchestrator::service::open_terminal_tab::McpOpenTerminalTabParams,
    cc_panes_orchestrator::service::rest_plan::*, cc_panes_orchestrator::service::rest_sessions::*,
    cc_panes_orchestrator::service::transport_auth::*, params_collaboration::*, params_dispatch::*,
    params_session::*, rmcp::handler::server::router::tool::ToolRouter,
    rmcp::handler::server::wrapper::Parameters, rmcp::model::Extensions, std::collections::HashSet,
    std::path::PathBuf,
};
#[path = "orchestrator_service/ports.rs"]
pub(crate) mod ports;
#[cfg(test)]
#[path = "orchestrator_service/refactor_guard_tests.rs"]
mod refactor_guard_tests;
#[path = "orchestrator_service/session_ports.rs"]
mod session_ports;
#[cfg(test)]
#[path = "orchestrator_service/session/status_listener_tests.rs"]
mod status_listener_tests;
#[cfg(test)]
#[path = "orchestrator_service/test_support.rs"]
mod test_support;
#[cfg(test)]
#[path = "orchestrator_service/test_support_app_state.rs"]
mod test_support_app_state;
#[cfg(test)]
#[path = "orchestrator_service/test_support_http.rs"]
mod test_support_http;
#[cfg(test)]
#[path = "orchestrator_service/test_support_recording.rs"]
mod test_support_recording;
#[path = "orchestrator_service/hooks/transition_listeners.rs"]
mod transition_listeners;
#[cfg(test)]
#[path = "orchestrator_service/hooks/transition_listeners_tests.rs"]
mod transition_listeners_tests;
#[cfg(test)]
#[path = "orchestrator_service/transport/guest_auth_tests.rs"]
mod transport_guest_auth_tests;
#[cfg(test)]
#[path = "orchestrator_service/transport/rest_tests.rs"]
mod transport_rest_tests;
#[cfg(test)]
#[path = "orchestrator_service/transport/router_tests.rs"]
mod transport_router_tests;
use cc_panes_core::orchestration::report_delivery_cache::{FailedReportCache, SentReportCache};
use desktop_tools::*;
pub(crate) use forwarded_tools::ForwardedToolDispatcher;
pub use lifecycle::*;
use ports::events;
use ports::FromTauri;
use session_ports::*;
use tauri_browser_control::*;
use transition_listeners::*;

use crate::ccchan_service::CCChanService;
use crate::models::task_binding::TaskBinding;
use crate::services::rest_rate_limit::RestRateLimiter;
use crate::services::{
    BrowserOpenTabEvent, BrowserTabManager, ExternalSkillRegistry, LaunchHistoryService,
    LaunchProfileService, MemoryService, NotificationRequest, NotificationService, ProjectService,
    ProviderService, ScreenshotService, SessionRestoreService, SettingsService, SharedMcpService,
    SkillService, SpecService, SshMachineService, TaskQueueService, TerminalBackendKind,
    TerminalBackendState, TerminalService, TodoService, WorkspaceService,
};
use crate::utils::AppPaths;
use anyhow::Result;
use cc_panes_core::models::CreateSessionRequest as CoreCreateSessionRequest;
use cc_panes_core::services::terminal_service::SessionStatus;
use cc_panes_core::services::terminal_service::SessionStatusInfo;
use cc_panes_core::services::CursorBridgeHub;
use cc_panes_core::services::PipeEventService;
use cc_panes_core::services::TerminalBackend;
use cc_panes_core::utils::orchestrator_manifest;
use serde::Serialize;
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tracing::{debug, error, info, warn};

// ============ OrchestratorService ============

pub struct OrchestratorService {
    retry_gate: Arc<dispatch_retry::RetryGate>,
    status: Arc<Mutex<OrchestratorStatus>>,
    token: crate::services::OrchestratorToken,
    /// 桥令牌：每次启动新生成，只写进 manifest 的 `bridge.token`（cc-panes-web 读），
    /// 不进任何 CLI 会话的环境或 MCP 配置。
    bridge_token: crate::services::OrchestratorToken,
    /// 远程调用方的访客令牌（`<data>/orchestrator-guest-tokens.json`，跨编排重启共用一份）。
    guest_tokens: Arc<cc_panes_orchestrator::guest_tokens::GuestTokenRegistry>,
    /// 串行化「更换令牌」（写 manifest + 换内存值）。
    rotate_lock: Mutex<()>,
    started_at: u64,
    /// 本次要监听的端口：固定端口，或逃生阀 `CC_PANES_ORCHESTRATOR_PORT` 指定的确定值。
    /// **不再来自 manifest**——manifest 里可能残留旧版本 `:0` 分配的 ephemeral 端口。
    listen_port: u16,
    binding_loop_active: Arc<AtomicBool>,
    cancel_tx: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    pending_queries: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<String>>>>,
    pending_worker_reports: Arc<Mutex<PendingReportMap>>,
    report_delivery_locks: Arc<ReportDeliveryLocks>,
    sent_report_keys: Arc<Mutex<SentReportCache>>,
    failed_report_events: Arc<Mutex<FailedReportCache>>,
    pending_directives: Arc<Mutex<PendingDirectiveMap>>,
    directive_delivery_locks: Arc<DirectiveDeliveryLocks>,
    ai_panels: Arc<Mutex<AiPanelRegistry>>,
    /// hook 驱动状态机：进程级单例，所有 session 共享
    session_state_machine: Arc<cc_panes_core::services::SessionStateMachine>,
    /// `orchestrator.host = auto` 时的宿主协调（route B S8a）；默认 `desktop` 下恒为空。
    host_coordinator: Mutex<HostCoordinatorSlot>,
    /// 协调器交给下一次 `start()` 的宿主任期（只在 auto 下有值）。
    pending_host_term: Mutex<Option<host_coordinator::DesktopHostTerm>>,
}

/// 协调线程句柄与「已在关停」标记。`start_host_term` 与 `shutdown` 在这把锁下互斥：
/// 关停之后协调器不可能再起编排监听。
#[derive(Default)]
struct HostCoordinatorSlot {
    registered: bool,
    handle: Option<host_coordinator::CoordinatorHandle>,
    shut_down: bool,
}

impl OrchestratorService {
    /// 端口来自固定常量（或逃生阀），token 仍复用上一轮 mcp-orchestrator.json，
    /// 让重启/更新后仍在跑的 CLI 会话注入的 `CC_PANES_API_*` 不失效。
    ///
    /// manifest 与端口的 dev/release 对应关系见 `ORCHESTRATOR_FIXED_PORT` 的文档表格：
    /// 本进程只读写自己数据目录（`AppPaths` 由 `APP_DIR_NAME` 决定）下的 manifest。
    pub fn new(app_paths: &AppPaths) -> Self {
        let token = match orchestrator_manifest::read_endpoint(app_paths.data_dir()) {
            Some((persisted_port, token)) => {
                info!(
                    "[orchestrator] reusing persisted token from mcp-orchestrator.json \
                     (persisted port {} ignored; port is fixed now)",
                    persisted_port
                );
                token
            }
            None => generate_token(),
        };
        Self {
            retry_gate: Arc::new(dispatch_retry::RetryGate::default()),
            status: Arc::new(Mutex::new(OrchestratorStatus::default())),
            token: crate::services::OrchestratorToken::new(token),
            bridge_token: crate::services::OrchestratorToken::new(generate_token()),
            guest_tokens: Arc::new(
                cc_panes_orchestrator::guest_tokens::GuestTokenRegistry::in_data_dir(
                    app_paths.data_dir(),
                ),
            ),
            rotate_lock: Mutex::new(()),
            started_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            listen_port: decide_port(),
            binding_loop_active: Arc::new(AtomicBool::new(false)),
            cancel_tx: Mutex::new(None),
            pending_queries: Arc::new(Mutex::new(HashMap::new())),
            pending_worker_reports: Arc::new(Mutex::new(HashMap::new())),
            report_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
            sent_report_keys: Arc::new(Mutex::new(SentReportCache::default())),
            failed_report_events: Arc::new(Mutex::new(FailedReportCache::default())),
            pending_directives: Arc::new(Mutex::new(HashMap::new())),
            directive_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
            ai_panels: Arc::new(Mutex::new(AiPanelRegistry::default())),
            session_state_machine: Arc::new(cc_panes_core::services::SessionStateMachine::new()),
            host_coordinator: Mutex::new(HostCoordinatorSlot::default()),
            pending_host_term: Mutex::new(None),
        }
    }

    /// 桌面的租约身份（与 `start()` 内 S1 租约任务同一个，协调器先拿到的租约由它续租）。
    pub(crate) fn host_lease_owner(
        &self,
    ) -> cc_panes_core::models::orchestration_lease::LeaseOwner {
        lease::desktop_lease_owner(self.started_at)
    }

    /// 采纳 manifest 里的会话 token（route B S8a）：daemon 当宿主期间写的 manifest 里的
    /// token 才是这段时间启动的 CLI 会话拿到的值。返回是否换了。
    pub(crate) fn adopt_manifest_token(&self, data_dir: &std::path::Path) -> bool {
        match orchestrator_manifest::read_endpoint(data_dir) {
            Some((_, token)) if token != self.token.current() => {
                self.token.replace(token);
                info!("[orchestrator] adopted the session token from the previous host's manifest");
                true
            }
            _ => false,
        }
    }

    /// 登记 auto 模式的宿主协调句柄（在协调线程起来**之前**），`shutdown()` 时一起停。
    /// 已在关停就立即取消，返回 `false`。
    pub(crate) fn register_host_coordinator(
        &self,
        mut handle: host_coordinator::CoordinatorHandle,
    ) -> bool {
        let mut slot = self
            .host_coordinator
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if slot.shut_down {
            handle.cancel();
            return false;
        }
        slot.registered = true;
        slot.handle = Some(handle);
        true
    }

    /// 协调器拿到租约后调：在与 `shutdown()` 互斥的锁下交出任期并起编排监听。
    /// 已在关停返回 `false`（不起）。
    pub(crate) fn start_host_term(
        &self,
        term: host_coordinator::DesktopHostTerm,
        start: impl FnOnce(),
    ) -> bool {
        let slot = self
            .host_coordinator
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if slot.shut_down {
            return false;
        }
        *self
            .pending_host_term
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(term);
        start();
        drop(slot);
        true
    }

    /// `start()` 取走协调器交来的任期；默认 `desktop` 下为 `None`（S1 路径）。
    fn take_host_term(&self) -> Option<host_coordinator::DesktopHostTerm> {
        self.pending_host_term
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }

    /// The configured mode can change before restart. Use the actual coordinator
    /// installed at boot when deciding which process owns the endpoint.
    pub(crate) fn coordinated(&self) -> bool {
        self.host_coordinator
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .registered
    }

    pub(crate) fn shutting_down(&self) -> bool {
        self.host_coordinator
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .shut_down
    }

    pub(crate) fn manifest_identity(&self) -> (u32, u64) {
        (std::process::id(), self.started_at)
    }

    /// 获取服务器端口
    pub fn port(&self) -> Option<u16> {
        self.status
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .port
    }

    /// 获取当前监听绑定决策（None = 尚未启动）
    pub fn bind_decision(&self) -> Option<OrchestratorBindDecision> {
        self.status
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .bind
            .clone()
    }

    pub fn status(&self) -> OrchestratorStatus {
        self.status
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub fn shutdown(&self) {
        {
            let mut slot = self
                .host_coordinator
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            slot.shut_down = true;
            if let Some(mut coordinator) = slot.handle.take() {
                coordinator.cancel();
            }
        }
        if let Some(cancel_tx) = self
            .cancel_tx
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            let _ = cancel_tx.send(true);
        }
    }

    /// 获取认证 token（当前值；可能已被 [`Self::rotate_token`] 更换过）
    pub fn token(&self) -> String {
        self.token.current()
    }

    /// 共享令牌句柄（重负载门禁等独立路由与本服务共用，换令牌时一起失效）。
    pub fn shared_token(&self) -> crate::services::OrchestratorToken {
        self.token.clone()
    }

    /// 更换令牌：先把新令牌写进 `mcp-orchestrator.json`（重启后沿用新值、新会话按 manifest
    /// 拿到新值），再换内存值——之后带旧令牌的请求一律 401。返回新令牌。
    ///
    /// 已在运行的 CLI 会话启动时把旧令牌写进了环境变量 / 会话 MCP 配置，无法热更新：
    /// 它们的 MCP 调用与 hook 上报会失败，直到关闭后重新打开。
    pub fn rotate_token(&self, data_dir: &std::path::Path) -> crate::utils::AppResult<String> {
        let _guard = self
            .rotate_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let next = generate_token();
        if self.shutting_down() {
            return Err(crate::utils::AppError::from("Orchestrator shutting down"));
        }
        let expected = Some(self.manifest_identity());
        let written =
            cc_panes_core::utils::orchestrator_manifest_lifecycle::rotate_token_for_owner(
                data_dir, &next, expected,
            )
            .map_err(|error| {
                crate::utils::AppError::from(format!(
                    "failed to persist orchestrator token: {error:#}"
                ))
            })?;
        if !written {
            return Err(crate::utils::AppError::from(
                "Orchestrator changed during token rotation",
            ));
        }
        self.token.replace(next.clone());
        info!("[orchestrator] bearer token rotated");
        Ok(next)
    }

    /// 给远程电脑上由本机启动的会话签一枚访客令牌（只对 `/mcp` 有效，调用方身份固定为
    /// `launch_id`）。返回明文令牌，仅此一次可见；同一 `launch_id` 的旧令牌作废。
    pub fn issue_guest_token(
        &self,
        device_id: &str,
        launch_id: &str,
        label: &str,
    ) -> crate::utils::AppResult<String> {
        self.guest_tokens
            .issue(cc_panes_orchestrator::guest_tokens::GuestGrantRequest {
                device_id: device_id.to_string(),
                launch_id: launch_id.to_string(),
                label: label.to_string(),
            })
            .map_err(|error| {
                crate::utils::AppError::from(format!("failed to issue guest token: {error:#}"))
            })
    }

    /// 吊销某次启动的访客令牌，返回吊销条数。
    pub fn revoke_guest_launch(&self, launch_id: &str) -> crate::utils::AppResult<usize> {
        self.guest_tokens.revoke_launch(launch_id).map_err(|error| {
            crate::utils::AppError::from(format!("failed to revoke guest token: {error:#}"))
        })
    }

    /// 吊销某台设备的全部访客令牌，返回吊销条数。
    pub fn revoke_guest_device(&self, device_id: &str) -> crate::utils::AppResult<usize> {
        self.guest_tokens.revoke_device(device_id).map_err(|error| {
            crate::utils::AppError::from(format!("failed to revoke guest tokens: {error:#}"))
        })
    }

    /// 访客令牌登记簿（与 `AppState::guest_tokens` 同一份）。
    pub fn guest_tokens(&self) -> Arc<cc_panes_orchestrator::guest_tokens::GuestTokenRegistry> {
        self.guest_tokens.clone()
    }

    /// 获取 SessionStateMachine 共享引用（terminal_service::set_state_machine 用）
    pub fn session_state_machine(&self) -> Arc<cc_panes_core::services::SessionStateMachine> {
        self.session_state_machine.clone()
    }

    /// 校正用户可见的状态查询结果；不改写 backend 或状态机中的原始状态。
    pub fn adjust_terminal_statuses_for_query(&self, statuses: &mut [SessionStatusInfo]) {
        for status in statuses {
            adjust_session_status_info_for_query(&self.session_state_machine, status);
        }
    }

    /// 获取 pending_queries 引用（用于 respond command）
    pub fn pending_queries(
        &self,
    ) -> Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<String>>>> {
        self.pending_queries.clone()
    }

    pub fn list_ai_panels(&self) -> Vec<AiPanel> {
        self.ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .list()
    }

    pub fn record_ai_panel_event(
        &self,
        panel_id: &str,
        action: &str,
        payload: Option<serde_json::Value>,
    ) -> std::result::Result<(), String> {
        self.ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .record_event(panel_id, action, payload)
    }

    /// 用户显式删除面板时，历史行和活跃注册表必须在同一把注册表锁内一起移除。
    /// `persist_ai_panel` 也持有这把锁写库，因此并发 update 不会在删除后把历史行复活。
    pub fn delete_ai_panel(
        &self,
        repo: &cc_panes_core::repository::AiPanelRepository,
        panel_id: &str,
    ) -> std::result::Result<bool, String> {
        let mut registry = self
            .ai_panels
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let deleted = repo.delete(panel_id)?;
        let removed_live = registry.remove_any(panel_id);
        Ok(deleted || removed_live)
    }
}

/// 桥子路由的凭证：取自 AppState 的两枚令牌（同一份句柄，轮换可见）。
fn bridge_credentials(state: &AppState) -> crate::services::bridge_auth::BridgeCredentials {
    crate::services::bridge_auth::BridgeCredentials::new(
        state.token.clone(),
        state.bridge_token.clone(),
    )
}

#[cfg(test)]
#[path = "orchestrator_service_tests.rs"]
mod tests;

/// 远程会话解除登记（kill / 确认已结束）或设备移除时吊销对应访客令牌
/// （docs/111「远程会话回连本机编排」）。应用重启不经过这里，令牌照常有效。
impl cc_panes_core::services::remote_terminal::RemoteSessionReleaseHook for OrchestratorService {
    fn launch_released(&self, launch_id: &str) {
        match self.revoke_guest_launch(launch_id) {
            Ok(revoked) => debug!(%launch_id, revoked, "[orchestrator] guest token released"),
            Err(error) => warn!(%launch_id, %error, "[orchestrator] guest token revoke failed"),
        }
    }

    fn device_forgotten(&self, device_id: &str) {
        match self.revoke_guest_device(device_id) {
            Ok(revoked) => debug!(%device_id, revoked, "[orchestrator] guest tokens released"),
            Err(error) => warn!(%device_id, %error, "[orchestrator] guest tokens revoke failed"),
        }
    }
}
