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

#[path = "orchestrator_service/ui/ai_panel.rs"]
mod ai_panel;
#[cfg(test)]
#[path = "orchestrator_service/app_state_tests.rs"]
mod app_state_tests;
#[cfg(test)]
#[path = "orchestrator_service/app_state_wiring_tests.rs"]
mod app_state_wiring_tests;
#[path = "orchestrator_service/collaboration/binding_tools.rs"]
mod binding_tools;
#[cfg(test)]
#[path = "orchestrator_service/collaboration/binding_tools_tests.rs"]
mod binding_tools_tests;
#[path = "orchestrator_service/bot_tools.rs"]
mod bot_tools;
#[path = "orchestrator_service/ui/browser_control.rs"]
mod browser_control;
#[path = "orchestrator_service/ui/browser_instruction.rs"]
mod browser_instruction;
#[path = "orchestrator_service/ui/browser_tools.rs"]
mod browser_tools;
#[path = "orchestrator_service/context.rs"]
mod context;
#[path = "orchestrator_service/create_worktree.rs"]
mod create_worktree;
#[path = "orchestrator_service/admin/cursor_bridge_tools.rs"]
mod cursor_bridge_tools;
#[path = "orchestrator_service/desktop_tools.rs"]
mod desktop_tools;
#[path = "orchestrator_service/collaboration/directives.rs"]
mod directives;
#[path = "orchestrator_service/dispatch/dispatch.rs"]
mod dispatch;
#[path = "orchestrator_service/dispatch_attribution.rs"]
mod dispatch_attribution;
#[path = "orchestrator_service/dispatch_retry.rs"]
mod dispatch_retry;
#[path = "orchestrator_service/dispatch_retry_client.rs"]
mod dispatch_retry_client;
#[cfg(test)]
#[path = "orchestrator_service/dispatch/dispatch_tools_tests.rs"]
mod dispatch_tools_tests;
#[path = "orchestrator_service/ui/files_panes.rs"]
mod files_panes;
#[path = "orchestrator_service/github_tools.rs"]
mod github_tools;
#[path = "orchestrator_service/session/history_tools.rs"]
mod history_tools;
#[path = "orchestrator_service/host_coordinator.rs"]
pub(crate) mod host_coordinator;
#[path = "orchestrator_service/session/io_tools.rs"]
mod io_tools;
#[path = "orchestrator_service/session/launch.rs"]
mod launch;
#[cfg(test)]
#[path = "orchestrator_service/session/launch_paths_tests.rs"]
mod launch_paths_tests;
#[path = "orchestrator_service/session/launch_ports.rs"]
mod launch_ports;
#[cfg(test)]
#[path = "orchestrator_service/session/launch_ports_tests.rs"]
mod launch_ports_tests;
#[path = "orchestrator_service/admin/launch_profile_tools.rs"]
mod launch_profile_tools;
#[path = "orchestrator_service/session/launch_prompt.rs"]
mod launch_prompt;
#[path = "orchestrator_service/session/launch_runtime.rs"]
mod launch_runtime;
#[path = "orchestrator_service/session/launch_service.rs"]
mod launch_service;
#[path = "orchestrator_service/session/launch_spec.rs"]
mod launch_spec;
#[path = "orchestrator_service/lease.rs"]
mod lease;
#[path = "orchestrator_service/lifecycle.rs"]
mod lifecycle;
#[path = "orchestrator_service/admin/mcp_config_tools.rs"]
mod mcp_config_tools;
#[path = "orchestrator_service/mcp/handler.rs"]
mod mcp_handler;
#[path = "orchestrator_service/admin/memory_todo_skill_tools.rs"]
mod memory_todo_skill_tools;
#[path = "orchestrator_service/mesh_tools.rs"]
mod mesh_tools;
#[path = "orchestrator_service/open_terminal_tab.rs"]
mod open_terminal_tab;
#[path = "orchestrator_service/ui/tauri_browser_control.rs"]
mod tauri_browser_control;
use cc_panes_orchestrator::mcp::{params_collaboration, params_dispatch, params_session};
pub(crate) use cc_panes_orchestrator::pending_approval;
#[path = "orchestrator_service/collaboration/plan_tools.rs"]
mod plan_tools;
#[path = "orchestrator_service/ports.rs"]
pub(crate) mod ports;
#[path = "orchestrator_service/ports_shared.rs"]
mod ports_shared;
#[cfg(test)]
#[path = "orchestrator_service/refactor_guard_tests.rs"]
mod refactor_guard_tests;
#[path = "orchestrator_service/collaboration/reports.rs"]
mod reports;
#[path = "orchestrator_service/transport/rest_hooks.rs"]
mod rest_hooks;
#[path = "orchestrator_service/transport/rest_launch.rs"]
mod rest_launch;
#[path = "orchestrator_service/transport/rest_memory.rs"]
mod rest_memory;
#[path = "orchestrator_service/transport/rest_plan.rs"]
mod rest_plan;
#[path = "orchestrator_service/transport/rest_sessions.rs"]
mod rest_sessions;
#[path = "orchestrator_service/admin/runner_tools.rs"]
mod runner_tools;
#[path = "orchestrator_service/session_ports.rs"]
mod session_ports;
#[path = "orchestrator_service/ssh_machine_tools.rs"]
mod ssh_machine_tools;
#[cfg(test)]
#[path = "orchestrator_service/session/status_listener_tests.rs"]
mod status_listener_tests;
#[path = "orchestrator_service/session/status_wait.rs"]
mod status_wait;
#[path = "orchestrator_service/tab_message_recovery.rs"]
mod tab_message_recovery;
#[path = "orchestrator_service/tab_messaging.rs"]
mod tab_messaging;
#[path = "orchestrator_service/dispatch/task_status.rs"]
mod task_status;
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
#[path = "orchestrator_service/transfer_tools.rs"]
mod transfer_tools;
#[path = "orchestrator_service/hooks/transition_listeners.rs"]
mod transition_listeners;
#[cfg(test)]
#[path = "orchestrator_service/hooks/transition_listeners_tests.rs"]
mod transition_listeners_tests;
#[path = "orchestrator_service/transport/auth.rs"]
mod transport_auth;
#[cfg(test)]
#[path = "orchestrator_service/transport/rest_tests.rs"]
mod transport_rest_tests;
#[path = "orchestrator_service/transport/router.rs"]
mod transport_router;
#[cfg(test)]
#[path = "orchestrator_service/transport/router_tests.rs"]
mod transport_router_tests;
#[path = "orchestrator_service/worker_permissions.rs"]
mod worker_permissions;
#[path = "orchestrator_service/worker_report_requests.rs"]
mod worker_report_requests;
#[path = "orchestrator_service/worker_supervision.rs"]
mod worker_supervision;
#[path = "orchestrator_service/admin/workspace_tools.rs"]
mod workspace_tools;
pub use ai_panel::*;
use browser_control::*;
use browser_instruction::*;
#[cfg(test)]
use browser_tools::*;
pub use context::AppState;
use context::*;
use desktop_tools::*;
use directives::*;
pub use directives::{PendingDirective, PendingDirectiveMap};
use files_panes::*;
use io_tools::*;
use launch_profile_tools::*;
use launch_runtime::*;
pub use lifecycle::*;
use ports::events;
use ports::FromTauri;
use tauri_browser_control::*;
#[path = "orchestrator_service/workbench_tools.rs"]
mod workbench_tools;
#[path = "orchestrator_service/workflow_tools.rs"]
mod workflow_tools;
use cc_panes_core::orchestration::report_delivery_cache::{FailedReportCache, SentReportCache};
use dispatch::*;
use launch::*;
use launch_ports::*;
use launch_prompt::*;
use launch_service::*;
use launch_spec::*;
use open_terminal_tab::McpOpenTerminalTabParams;
use params_collaboration::*;
use params_dispatch::*;
use params_session::*;
use reports::*;
pub use reports::{PendingReportMap, PendingWorkerReport};
use rest_hooks::*;
use rest_launch::*;
pub use rest_launch::{LaunchTaskRequest, LaunchTaskResponse, ProjectInfo, ProjectsResponse};
use rest_memory::*;
use rest_plan::*;
use rest_sessions::*;
use session_ports::*;
use status_wait::*;
use tab_messaging::McpMessageTabParams;
pub use task_status::TaskStatus;
use task_status::*;
use transition_listeners::*;
use transport_auth::*;
pub use transport_router::ApiError;
use transport_router::*;

use crate::ccchan_service::CCChanService;
use crate::models::task_binding::{
    CreateTaskBindingRequest, TaskBinding, TaskBindingQueryResult, TaskBindingRole,
    TaskBindingStatus, UpdateTaskBindingRequest,
};
use crate::models::todo::{
    CreateTodoRequest, TodoPriority, TodoQuery, TodoScope, TodoStatus, UpdateTodoRequest,
};
#[cfg(test)]
use crate::models::WslLaunchInfo;
use crate::models::{
    CliTool, LaunchProfile, LaunchProfileDraft, LaunchProfileMcpMode, LaunchProfileMcpPolicy,
    LaunchProfilePreviewRequest, LaunchProfileResolution, LaunchProfileSkillMode,
    LaunchProfileSkillPolicy, LaunchProviderSelection, SshConnectionInfo, Workspace,
};
use crate::services::rest_rate_limit::{RestEndpoint, RestRateLimiter};
use crate::services::{
    BrowserOpenTabEvent, BrowserTabManager, ExternalSkillRegistry, LaunchHistoryService,
    LaunchProfileService, MemoryService, NotificationRequest, NotificationService, ProjectService,
    ProviderService, ScreenshotService, SessionRestoreService, SettingsService, SharedMcpService,
    SkillService, SpecService, SshMachineService, TaskQueueService, TerminalBackendKind,
    TerminalBackendState, TerminalService, TodoService, WorkspaceService,
};
use crate::utils::{validate_command, validate_mcp_name, validate_path, AppPaths};
use anyhow::Result;
use axum::{
    extract::{DefaultBodyLimit, Json, Path as AxumPath, Query, Request, State},
    http::{self, HeaderMap, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
#[cfg(test)]
use cc_cli_adapters::CliToolRegistry;
use cc_cli_adapters::{normalize_cli_command, CORE_MCP_TOOLS};
use cc_memory::models::{
    MemoryCategory, MemoryQuery, MemoryScope, StoreMemoryRequest, UpdateMemoryRequest,
};
use cc_panes_core::events::{PipeEventKind, PipeEventPhase};
use cc_panes_core::models::settings::CliLauncherOverride;
use cc_panes_core::models::shared_mcp::{
    BridgeMode, SharedMcpConfig, SharedMcpServerConfig, SharedMcpServerStatus,
};
use cc_panes_core::models::{
    CreateSessionRequest as CoreCreateSessionRequest, CursorBridgeAction, CursorBridgeModelPref,
    CursorBridgeModelTarget, CursorBridgeSessionControl, CursorBridgeSessionMode, PortReservation,
    RunnerInstance, RunnerInstanceStatus, RunnerProfile, RunnerStartResult, RunnerStartStatus,
    TaskDispatchEnvelope, TaskDispatchPlan, TaskDispatchRequest,
};
use cc_panes_core::services::mcp_config_service::McpServerConfig;
use cc_panes_core::services::terminal_service::{
    wrap_bracketed_paste, KillReason, SessionStatus, SessionStatusInfo,
};
use cc_panes_core::services::TerminalBackend;
use cc_panes_core::services::{
    dispatch_permission_yolo_mode, resolve_dispatch_cwd, CursorBridgeCreateSpec, CursorBridgeHub,
    CursorBridgeService, TaskDispatchService,
};
use cc_panes_core::services::{PipeEventRequest, PipeEventService};
use cc_panes_core::utils::orchestrator_manifest;
use cc_panes_core::utils::{mint_birth_anchors, simplify_path_str};
use rmcp::{
    handler::server::router::tool::ToolRouter,
    handler::server::wrapper::Parameters,
    model::{Extensions, ServerCapabilities, ServerInfo},
    tool, tool_router, ServerHandler,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::net::SocketAddr;
#[cfg(test)]
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tracing::{debug, error, info, warn};

// ============ 数据模型 ============

pub use cc_panes_core::services::session_launch::OrchestratorLaunchEvent;

/// 文件浏览器导航事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorOpenFolderEvent {
    pub path: String,
}

/// 编辑器打开文件事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorOpenFileEvent {
    pub file_path: String,
    pub project_path: String,
    pub title: String,
    /// 发起本次打开的 PTY 会话 id（MCP 调用方）。前端据此把编辑器标签落到
    /// **指挥者所在布局**；None = 无调用方身份，落当前布局。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller_session_id: Option<String>,
}

/// 编辑器关闭文件事件
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorCloseFileEvent {
    pub file_path: String,
}

/// 前端查询请求事件（携带 request_id 用于匹配响应）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorQueryEvent {
    pub request_id: String,
}

// ============ 共享状态 ============

/// Per-profile start locks prevent duplicate runner launches between the
/// active-instance check and PTY/session registration.
#[derive(Default)]
pub struct StartLocks {
    locks: tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl StartLocks {
    async fn acquire(&self, profile_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().await;
            locks
                .entry(profile_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        lock.lock_owned().await
    }
}

fn caller_launch_id_from_extensions(extensions: &Extensions) -> Option<String> {
    extensions
        .get::<http::request::Parts>()
        .and_then(|parts| parts.uri.query())
        .and_then(|query| {
            query.split('&').find_map(|pair| {
                pair.strip_prefix("launchId=")
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            })
        })
}

// ============ OrchestratorService ============

pub struct OrchestratorService {
    retry_gate: Arc<dispatch_retry::RetryGate>,
    status: Arc<Mutex<OrchestratorStatus>>,
    token: crate::services::OrchestratorToken,
    /// 桥令牌：每次启动新生成，只写进 manifest 的 `bridge.token`（cc-panes-web 读），
    /// 不进任何 CLI 会话的环境或 MCP 配置。
    bridge_token: crate::services::OrchestratorToken,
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
        cc_panes_core::utils::orchestrator_manifest_lifecycle::rotate_token(data_dir, &next)
            .map_err(|error| {
                crate::utils::AppError::from(format!(
                    "failed to persist orchestrator token: {error:#}"
                ))
            })?;
        self.token.replace(next.clone());
        info!("[orchestrator] bearer token rotated");
        Ok(next)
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

// ============ MCP Server 层 ============

// ---- Workspace MCP 参数 ----

// ---- Todo MCP 参数 ----

// ---- Memory MCP 参数 ----

// ---- Skill MCP 参数 ----

// ---- File MCP 参数 ----

// ---- PTY Control MCP 参数 ----

// ---- Launch History / Resume Sessions MCP 参数 ----

/// `/mcp`（core，会话常驻）还是 `/mcp-full`（全量，ctl / UI 用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpSurface {
    Core,
    Full,
}

/// 编排端口上 MCP 工具面的挂载点：`/mcp` 是注入给 CLI 会话的 core 面，
/// `/mcp-full` 是全量面（ctl / UI）。`build_router` 按此表挂载，拆分护栏按此表出快照。
const MCP_SURFACE_MOUNTS: [(&str, McpSurface); 2] =
    [("/mcp", McpSurface::Core), ("/mcp-full", McpSurface::Full)];

/// 宿主追加的 MCP 工具（docs/123 S6 第三片）：桌面是 Bot / Mesh / 内置浏览器
/// （`desktop_tools::desktop_tool_router`），无桌面的宿主给空路由。
type HostToolRouter = fn() -> ToolRouter<McpToolHandler>;

/// MCP 工具处理器
#[derive(Clone)]
struct McpToolHandler {
    state: AppState,
    tool_router: ToolRouter<McpToolHandler>,
    surface: McpSurface,
}

impl McpToolHandler {
    /// 全量工具面（`/mcp-full`）。
    fn new(state: AppState) -> Self {
        Self::for_surface(state, McpSurface::Full)
    }

    /// 按工具面构造 handler；工具集合只由 [`Self::router_for_surface`] 决定。
    fn for_surface(state: AppState, surface: McpSurface) -> Self {
        let host_tools = (state.host_tools)();
        Self {
            state,
            tool_router: Self::router_for_surface(surface, host_tools),
            surface,
        }
    }

    /// 某个工具面实际暴露的路由（纯函数，生产与拆分护栏共用同一推导）：
    /// Full = 全量；Core = 全量减去不在 [`CORE_MCP_TOOLS`] 里的。
    /// `host_tools` 是宿主追加的工具（`AppState.host_tools`；桌面见 `desktop_tools`）。
    fn router_for_surface(surface: McpSurface, host_tools: ToolRouter<Self>) -> ToolRouter<Self> {
        let mut tool_router = Self::tool_router() + host_tools;
        if surface == McpSurface::Core {
            let names: Vec<String> = tool_router
                .list_all()
                .into_iter()
                .map(|tool| tool.name.to_string())
                .collect();
            for name in names {
                if !CORE_MCP_TOOLS.contains(&name.as_str()) {
                    tool_router.remove_route(&name);
                }
            }
        }
        tool_router
    }

    /// Which workspace owns a registered project path.
    fn workspace_of_project(&self, path: &str) -> Option<String> {
        let workspaces = self.state.workspace_service.list_workspaces().ok()?;
        workspaces
            .into_iter()
            .find(|ws| {
                ws.projects
                    .iter()
                    .any(|p| registered_path_matches(&p.path, path))
            })
            .map(|ws| ws.name)
    }

    /// The caller's launch record (workspace + project it is running in), if the MCP call
    /// carries a launchId.
    fn caller_launch_record(
        &self,
        extensions: &Extensions,
    ) -> Option<cc_panes_core::repository::LaunchRecord> {
        let launch_id = caller_launch_id_from_extensions(extensions)?;
        self.state
            .launch_history_service
            .find_by_launch_id(&launch_id)
            .ok()
            .flatten()
    }
}

impl McpToolHandler {
    /// 全部工具 = 主路由 + 各子模块路由（子模块只在这里追加一项）。
    fn tool_router() -> ToolRouter<Self> {
        Self::dispatch_tool_router()
            + Self::launch_tool_router()
            + Self::workflow_tool_router()
            + Self::ai_panel_tool_router()
            + Self::runner_tool_router()
            + Self::cursor_bridge_tool_router()
            + Self::launch_profile_tool_router()
            + Self::mcp_config_tool_router()
            + Self::workspace_tool_router()
            + Self::memory_todo_skill_tool_router()
            + Self::task_status_tool_router()
            + Self::open_terminal_tab_tool_router()
            + Self::create_worktree_tool_router()
            + Self::ssh_machine_tool_router()
            + Self::github_tool_router()
            + Self::ui_files_tool_router()
            + Self::history_tool_router()
            + Self::session_io_tool_router()
            + Self::binding_tool_router()
            + Self::plan_tool_router()
            + Self::workbench_tool_router()
    }
}

// ============ 路径白名单 ============

use cc_panes_core::services::session_launch::{
    normalize_path, project_path_is_registered, registered_path_matches,
};

fn mark_project_path_seen(seen: &mut HashSet<String>, path: &str) -> bool {
    seen.insert(normalize_path(path))
}

/// 检查项目路径是否在已注册列表中（DB 项目 + 工作空间项目）
fn is_project_registered(state: &AppState, path: &str) -> bool {
    project_path_is_registered(&state.project_service, &state.workspace_service, path)
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    include!("orchestrator_message_safety_tests.rs");
    include!("orchestrator_directive_fifo_tests.rs");
    include!("orchestrator_tab_message_tests.rs");
    include!("orchestrator_report_idempotency_tests.rs");
    include!("orchestrator_report_request_tests.rs");
    include!("orchestrator_open_terminal_tests.rs");
    use std::sync::atomic::{AtomicBool, Ordering};

    /// open_browser_tab 返回 tabId 前必须保证原生 webview 已存在。前端只在标签可见时
    /// 建 webview，标签落在用户没在看的布局里时，不补建就会让后续 browser_* 全报
    /// unknown browser tab。依赖 Wry AppHandle，只能扫源码守住接线。
    #[test]
    fn open_browser_tab_ensures_a_webview_before_reporting_success() {
        // 函数可能被拆分搬到 orchestrator_service/ 下任意文件，扫全部生产代码段。
        let production = super::refactor_guard_tests::orchestrator_production_source();
        let production = production.as_str();
        let body = production
            .split("async fn open_browser_tab(")
            .nth(1)
            .expect("open_browser_tab exists");
        let body = &body[..body.find("\n    }\n").unwrap()];
        assert!(
            body.contains(
                "finish_open_browser_tab(&self.state.browser_control, &event, &response)"
            ),
            "open_browser_tab must hand the frontend reply to finish_open_browser_tab"
        );
        // 收尾步骤（取实际 tabId → 补建 webview → 报成功）的行为测试在 browser_control.rs。
        let finish = production
            .split("async fn finish_open_browser_tab(")
            .nth(1)
            .expect("finish_open_browser_tab exists");
        let finish = &finish[..finish.find("\n}\n").unwrap()];
        let ensure = finish
            .find("ensure_browser_webview(")
            .expect("open_browser_tab must ensure the native webview");
        let success = finish.find("\"success\": true").unwrap();
        assert!(
            ensure < success,
            "webview must exist before success is reported"
        );

        let helper = production
            .split("async fn ensure_browser_webview(")
            .nth(1)
            .expect("ensure_browser_webview exists");
        let helper = &helper[..helper.find("\n}\n").unwrap()];
        assert!(
            helper.contains("manager.contains(tab_id)"),
            "frontend gets a grace period first"
        );
        assert!(
            helper.contains(".ensure_background("),
            "falls back to a hidden backend webview"
        );
    }

    /// core 清单里的每个名字都必须真有对应 `#[tool]`，否则是拼错了、会静默从 core 消失。
    #[test]
    fn core_tool_names_all_exist() {
        let router = McpToolHandler::tool_router() + desktop_tool_router();
        let missing: Vec<&str> = CORE_MCP_TOOLS
            .iter()
            .copied()
            .filter(|name| !router.has_route(name))
            .collect();
        assert!(
            missing.is_empty(),
            "CORE_MCP_TOOLS 里不存在的工具: {missing:?}"
        );
        let mut sorted = CORE_MCP_TOOLS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            CORE_MCP_TOOLS.len(),
            "CORE_MCP_TOOLS 有重复项"
        );
    }

    /// core 面 = 全量减非 core；管理台工具不能漏进会话。
    #[test]
    fn core_surface_excludes_admin_tools() {
        let all =
            McpToolHandler::router_for_surface(McpSurface::Full, desktop_tool_router()).list_all();
        let names: Vec<String> =
            McpToolHandler::router_for_surface(McpSurface::Core, desktop_tool_router())
                .list_all()
                .into_iter()
                .map(|tool| tool.name.to_string())
                .collect();
        assert_eq!(names.len(), CORE_MCP_TOOLS.len());
        for admin in [
            "create_workspace",
            "create_runtime_config",
            "upsert_shared_mcp_server",
            "start_runner",
            "browser_evaluate",
            "open_file",
            "cursor_bridge",
            "launch_task",
            "get_task_dispatch",
            "list_claude_sessions",
            "register_plan_child",
        ] {
            assert!(!names.iter().any(|n| n == admin), "{admin} 不该在 core 面");
        }
        assert!(all.len() > names.len());
    }

    /// launch_task 派发的会话必须写出生凭证：缺凭证的会话重启后被 identity-mismatch
    /// 永久拦下（实测缺凭证会话里 41/47 是 launch_task 派的 wsl/codex worker）。
    #[tokio::test]
    async fn launch_task_persists_session_provenance() {
        let backend = Arc::new(LaunchPromptTestBackend::default());
        backend.claims.store(true, Ordering::SeqCst);
        let state = Arc::new(TerminalBackendState::new(backend.clone()));
        let (restore, _tmp) = make_session_restore_service();

        let (session_id, _, _) = create_launch_session(
            state,
            Some(restore.clone()),
            backend_session_creator(),
            launch_prompt_test_request(),
            None,
            std::time::Duration::ZERO,
        )
        .await
        .expect("create launch session");

        assert_eq!(session_id, "launch-session-1");
        assert!(
            restore
                .list_sessions_missing_provenance()
                .expect("query missing")
                .is_empty(),
            "凭证行必须在 session id 返回前落库"
        );
        let saved = restore.load_sessions().expect("load sessions");
        let row = saved
            .iter()
            .find(|s| s.session_id == session_id)
            .expect("observation row");
        assert_eq!(row.daemon_generation, Some(11));
        assert_eq!(row.birth_nonce.as_deref(), Some("nonce-launch-session-1"));
    }

    /// 老 daemon 没有凭证能力：跳过，且绝不能因此把会话清理掉。
    #[tokio::test]
    async fn launch_task_skips_provenance_without_claims_support() {
        let backend = Arc::new(LaunchPromptTestBackend::default());
        let state = Arc::new(TerminalBackendState::new(backend.clone()));
        let (restore, _tmp) = make_session_restore_service();

        let (session_id, _, _) = create_launch_session(
            state,
            Some(restore.clone()),
            backend_session_creator(),
            launch_prompt_test_request(),
            None,
            std::time::Duration::ZERO,
        )
        .await
        .expect("create launch session");

        assert_eq!(session_id, "launch-session-1");
        assert!(restore.load_sessions().expect("load").is_empty());
        assert!(backend
            .kills
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_empty());
    }

    /// fail-closed：凭证落不了库就杀掉刚建的会话并把错误抛给调用方，不静默吞掉。
    #[tokio::test]
    async fn launch_task_kills_session_when_provenance_persist_fails() {
        let backend = Arc::new(LaunchPromptTestBackend::default());
        backend.claims.store(true, Ordering::SeqCst);
        backend.omit_provenance.store(true, Ordering::SeqCst);
        let state = Arc::new(TerminalBackendState::new(backend.clone()));
        let (restore, _tmp) = make_session_restore_service();

        let error = create_launch_session(
            state,
            Some(restore.clone()),
            backend_session_creator(),
            launch_prompt_test_request(),
            None,
            std::time::Duration::ZERO,
        )
        .await
        .expect_err("must fail closed");

        assert!(error.contains("provenance"), "unexpected error: {error}");
        assert_eq!(
            backend
                .kills
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_slice(),
            ["launch-session-1"]
        );
        assert!(restore.load_sessions().expect("load").is_empty());
    }

    /// 新建会话超时：cancel_launch 先发，后台创建落地后按 LaunchTimeout 杀掉——
    /// 漏掉任一步就是一条无人引用、却真实在跑的孤儿 PTY。
    #[tokio::test(start_paused = true)]
    async fn launch_timeout_cancels_launch_and_kills_fresh_session() {
        let (error, events) = run_launch_timeout(false).await;

        assert!(
            error.starts_with("[LAUNCH_TIMEOUT]"),
            "错误必须带可识别前缀，前端据此分流：{error}"
        );
        assert!(
            error.contains(&CREATE_LAUNCH_DEADLINE.as_millis().to_string()),
            "错误应报出实际超时预算：{error}"
        );
        assert_eq!(
            events[0],
            ReclaimEvent::CancelLaunch("launch-id".to_string()),
            "cancel_launch 必须用请求里的 launch_id"
        );
        assert_eq!(
            events[1],
            ReclaimEvent::KillWithReason("slow-session-1".to_string(), KillReason::LaunchTimeout),
            "新建会话必须真杀，且 reason 是 LaunchTimeout（前端据此保留标签）"
        );
    }

    /// 复用既有会话超时：只放写权限，**绝不能杀**——那是用户还在用的活会话，
    /// 杀掉等于「启动慢了一下，正在跑的 agent 没了」。
    #[tokio::test(start_paused = true)]
    async fn launch_timeout_releases_reused_session_without_killing_it() {
        let (error, events) = run_launch_timeout(true).await;

        assert!(error.starts_with("[LAUNCH_TIMEOUT]"), "unexpected: {error}");
        assert_eq!(
            events[0],
            ReclaimEvent::CancelLaunch("launch-id".to_string())
        );
        assert_eq!(
            events[1],
            ReclaimEvent::Release("slow-session-1".to_string())
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ReclaimEvent::KillWithReason(..))),
            "复用路径出现 kill = 杀掉用户的活会话：{events:?}"
        );
    }

    #[tokio::test]
    async fn launch_multiline_prompt_submits_after_ready() {
        let backend = Arc::new(LaunchPromptTestBackend::default());
        backend.ready.store(true, Ordering::SeqCst);
        let state = Arc::new(TerminalBackendState::new(backend.clone()));

        let (session_id, _, _) = create_launch_session(
            state,
            None,
            backend_session_creator(),
            launch_prompt_test_request(),
            Some("first\nsecond".to_string()),
            std::time::Duration::ZERO,
        )
        .await
        .expect("create ready launch");

        assert_eq!(session_id, "launch-session-1");
        let creates = backend
            .creates
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert_eq!(creates.len(), 1);
        assert_eq!(creates[0].initial_prompt, None);
        assert_eq!(
            backend
                .submits
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_slice(),
            [("launch-session-1".to_string(), "first\nsecond".to_string())]
        );
    }

    #[tokio::test]
    async fn launch_multiline_prompt_timeout_restarts_with_positional_prompt() {
        let backend = Arc::new(LaunchPromptTestBackend::default());
        let state = Arc::new(TerminalBackendState::new(backend.clone()));

        let (session_id, _, _) = create_launch_session(
            state,
            None,
            backend_session_creator(),
            launch_prompt_test_request(),
            Some("first\nsecond".to_string()),
            std::time::Duration::ZERO,
        )
        .await
        .expect("create fallback launch");

        assert_eq!(session_id, "launch-session-2");
        let creates = backend
            .creates
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert_eq!(creates.len(), 2);
        assert_eq!(creates[0].initial_prompt, None);
        assert_eq!(creates[1].initial_prompt.as_deref(), Some("first\nsecond"));
        assert_eq!(
            backend
                .kills
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_slice(),
            ["launch-session-1"]
        );
        assert!(backend
            .submits
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_empty());
    }

    #[test]
    fn mcp_register_plan_worker_params_parses_optional_worker_kind() {
        let params: McpRegisterPlanWorkerParams = serde_json::from_value(serde_json::json!({
            "sessionId": "pty-1",
            "projectPath": "D:/repo",
            "workerKind": "reviewer"
        }))
        .expect("params with workerKind should parse");
        assert_eq!(params.worker_kind.as_deref(), Some("reviewer"));

        let params: McpRegisterPlanWorkerParams = serde_json::from_value(serde_json::json!({
            "sessionId": "pty-1",
            "projectPath": "D:/repo"
        }))
        .expect("params without workerKind should parse");
        assert_eq!(params.worker_kind, None);
    }

    #[test]
    fn registered_project_path_matches_all_windows_runtime_forms() {
        let registered = r"D:\Repos\App";
        assert!(registered_path_matches(registered, r"d:\repos\app\"));
        assert!(registered_path_matches(registered, "/mnt/d/REPOS/APP"));
        assert!(registered_path_matches(
            registered,
            r"\\wsl.localhost\Ubuntu\mnt\d\Repos\App"
        ));
    }

    #[test]
    fn registration_and_list_dedup_keep_wsl_linux_identity_sensitive() {
        let mut seen = HashSet::new();
        assert!(mark_project_path_seen(&mut seen, r"D:\Repos\App"));
        assert!(!mark_project_path_seen(&mut seen, "/mnt/d/repos/app"));
        assert!(!mark_project_path_seen(
            &mut seen,
            r"\\wsl$\Ubuntu\mnt\d\REPOS\APP"
        ));

        assert!(mark_project_path_seen(
            &mut seen,
            r"\\wsl.localhost\Ubuntu\home\User\App"
        ));
        assert!(mark_project_path_seen(
            &mut seen,
            r"\\wsl.localhost\ubuntu\home\User\App"
        ));
        assert!(mark_project_path_seen(
            &mut seen,
            r"\\wsl.localhost\Ubuntu\home\user\App"
        ));
    }

    #[test]
    fn orchestrator_project_profile_omitted_workspace_matches_project_identity() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();
        let mut workspace = service
            .get_workspace("alpha")
            .expect("load alpha workspace");
        workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
        service
            .write_workspace_json("alpha", &workspace)
            .expect("persist project profile");

        let context = resolve_project_launch_context("/mnt/d/repos/app/", None, None, &service);

        assert_eq!(context.workspace_name.as_deref(), Some("alpha"));
        assert_eq!(
            context.launch_profile_id.as_deref(),
            Some("profile-project")
        );
    }

    #[test]
    fn orchestrator_project_profile_explicit_profile_overrides_project_binding() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();
        let mut workspace = service
            .get_workspace("alpha")
            .expect("load alpha workspace");
        workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
        service
            .write_workspace_json("alpha", &workspace)
            .expect("persist project profile");

        let context = resolve_project_launch_context(
            r"D:\Repos\App\",
            Some("alpha"),
            Some("profile-explicit"),
            &service,
        );

        assert_eq!(
            context.launch_profile_id.as_deref(),
            Some("profile-explicit")
        );
    }

    #[test]
    fn orchestrator_project_profile_inherits_workspace_then_project_then_explicit() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();
        let mut workspace = service.get_workspace("alpha").unwrap();
        workspace.launch_profile_id = Some("profile-workspace".into());
        workspace = service
            .save_workspace_snapshot("alpha", &workspace)
            .unwrap();
        let resolve = |explicit| {
            resolve_project_launch_context(r"D:\Repos\App", Some("alpha"), explicit, &service)
                .launch_profile_id
        };
        assert_eq!(resolve(None).as_deref(), Some("profile-workspace"));
        workspace.projects[0].launch_profile_id = Some("profile-project".into());
        service.write_workspace_json("alpha", &workspace).unwrap();
        assert_eq!(resolve(None).as_deref(), Some("profile-project"));
        assert_eq!(
            resolve(Some("profile-explicit")).as_deref(),
            Some("profile-explicit")
        );
    }

    #[test]
    fn orchestrator_project_profile_unbound_project_preserves_fallback() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();

        let context =
            resolve_project_launch_context(r"D:\Repos\App", Some("alpha"), None, &service);

        assert_eq!(context.workspace_name.as_deref(), Some("alpha"));
        assert_eq!(context.launch_profile_id, None);
    }

    #[test]
    fn orchestrator_project_profile_named_workspace_does_not_use_other_project_binding() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();
        service
            .create_workspace("other", None)
            .expect("create other workspace");
        service
            .add_project("other", r"D:\Repos\Other")
            .expect("register other project");
        let mut other = service
            .get_workspace("other")
            .expect("load other workspace");
        other.projects[0].launch_profile_id = Some("profile-other".to_string());
        service
            .write_workspace_json("other", &other)
            .expect("persist other project profile");

        let context =
            resolve_project_launch_context(r"D:\Repos\App", Some("other"), None, &service);

        assert_eq!(context.workspace_name.as_deref(), Some("other"));
        assert_eq!(context.launch_profile_id, None);
    }

    #[test]
    fn orchestrator_project_profile_mcp_and_rest_contexts_have_same_effective_profile() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();
        let mut workspace = service
            .get_workspace("alpha")
            .expect("load alpha workspace");
        workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
        service
            .write_workspace_json("alpha", &workspace)
            .expect("persist project profile");

        let mcp_context = resolve_project_launch_context(r"D:\Repos\App", None, None, &service);
        let rest_context = resolve_project_launch_context(r"D:\Repos\App", None, None, &service);

        assert_eq!(mcp_context.workspace_name, rest_context.workspace_name);
        assert_eq!(mcp_context.workspace_path, rest_context.workspace_path);
        assert_eq!(
            mcp_context.launch_profile_id,
            rest_context.launch_profile_id
        );
        assert_eq!(
            mcp_context.launch_profile_id.as_deref(),
            Some("profile-project")
        );
    }

    #[test]
    fn orchestrator_project_profile_yolo_gate_rejects_derived_profile() {
        let dir = tempfile::tempdir().expect("create launch profile test directory");
        let service = LaunchProfileService::new(dir.path().join("launch-profiles.json"));
        let profile = service
            .create_profile(LaunchProfileDraft {
                name: Some("Derived YOLO".to_string()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: HashMap::new(),
                target_tools: vec!["claude".to_string()],
                target_runtime: Some("local".to_string()),
                yolo_mode: true,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .expect("create derived YOLO profile");

        let error = resolve_orchestrator_launch_profile(
            &service,
            Some(profile.id.as_str()),
            "claude",
            "local",
            None,
            false,
        )
        .expect_err("derived YOLO profile must honor the orchestrator permission gate");

        assert!(error.contains("allowMcpYoloProfiles"));
        // Explicit default can safely override a YOLO profile; implicit defaults
        // still pass through the same gate (the first fixture profile is default).
        assert!(resolve_orchestrator_launch_profile(
            &service,
            Some(&profile.id),
            "claude",
            "local",
            Some(false),
            false
        )
        .is_ok());
        assert!(resolve_orchestrator_launch_profile(
            &service, None, "claude", "local", None, false
        )
        .is_err());
        assert!(resolve_orchestrator_launch_profile(
            &service,
            Some(&profile.id),
            "codex",
            "local",
            None,
            true
        )
        .is_err());
        // 运行配置不再区分运行位置：同一份 YOLO 配置在 WSL 下同样可解析，
        // 是否放行只取决于 allowMcpYoloProfiles 闸门。
        assert_eq!(
            resolve_orchestrator_launch_profile(
                &service,
                Some(&profile.id),
                "claude",
                "wsl",
                None,
                true
            ),
            Ok(Some(profile.id.clone()))
        );
        assert!(resolve_orchestrator_launch_profile(
            &service,
            Some(&profile.id),
            "claude",
            "wsl",
            None,
            false
        )
        .expect_err("derived YOLO profile is gated regardless of runtime")
        .contains("allowMcpYoloProfiles"));
        assert!(resolve_orchestrator_launch_profile(
            &service,
            Some("missing"),
            "claude",
            "local",
            None,
            true
        )
        .is_err());
    }

    #[test]
    fn orchestrator_project_profile_rest_response_serializes_effective_profile() {
        let response = LaunchTaskResponse {
            task_id: "task-1".to_string(),
            session_id: "session-1".to_string(),
            status: "launching".to_string(),
            runtime_kind: "local".to_string(),
            runtime_source: "default".to_string(),
            launch_profile_id: Some("profile-project".to_string()),
            notice: None,
            provider_id: None,
            provider_account_id: None,
        };

        let json = serde_json::to_value(response).expect("serialize launch response");
        assert_eq!(json["launchProfileId"], "profile-project");
    }

    #[test]
    fn orchestrator_project_profile_shared_request_projection_covers_mcp_and_rest() {
        let context = ProjectLaunchContext {
            workspace_name: Some("alpha".to_string()),
            workspace_path: Some(r"D:\Repos".to_string()),
            launch_profile_id: Some("profile-project".to_string()),
        };

        let mut mcp_request = launch_prompt_test_request();
        apply_project_launch_context_to_request(&mut mcp_request, &context);
        assert_eq!(mcp_request.workspace_name.as_deref(), Some("alpha"));
        assert_eq!(mcp_request.workspace_path.as_deref(), Some(r"D:\Repos"));
        assert_eq!(
            mcp_request.launch_profile_id.as_deref(),
            Some("profile-project")
        );

        let mut rest_request = launch_prompt_test_request();
        rest_request.workspace_path = Some(r"D:\Explicit".to_string());
        apply_project_launch_context_to_request(&mut rest_request, &context);
        assert_eq!(rest_request.workspace_name.as_deref(), Some("alpha"));
        assert_eq!(rest_request.workspace_path.as_deref(), Some(r"D:\Explicit"));
        assert_eq!(
            rest_request.launch_profile_id.as_deref(),
            Some("profile-project")
        );
    }

    #[test]
    fn orchestrator_project_profile_wsl_unc_matches_windows_project_identity() {
        let (_dir, service) = orchestrator_project_profile_workspace_service();
        let mut workspace = service
            .get_workspace("alpha")
            .expect("load alpha workspace");
        workspace.projects[0].launch_profile_id = Some("profile-project".to_string());
        service
            .write_workspace_json("alpha", &workspace)
            .expect("persist project profile");

        let context = resolve_project_launch_context(
            r"\\wsl.localhost\Ubuntu\mnt\d\repos\app",
            None,
            None,
            &service,
        );

        assert_eq!(context.workspace_name.as_deref(), Some("alpha"));
        assert_eq!(
            context.launch_profile_id.as_deref(),
            Some("profile-project")
        );
    }

    #[test]
    fn decide_bind_cases() {
        let wsl_used = |source: &str| Some(Ok(Some(source.to_string())));
        // (mode, wsl 使用探测, mirrored, 期望 host, reason 须包含)
        let cases: Vec<(
            &str,
            Option<Result<Option<String>, String>>,
            Option<bool>,
            &str,
            &str,
        )> = vec![
            // 显式模式忽略 WSL 信号
            ("loopback", None, Some(false), "127.0.0.1", ""),
            ("all", None, Some(true), "0.0.0.0", ""),
            // auto 且没有 WSL 使用：保持 loopback
            ("auto", Some(Ok(None)), None, "127.0.0.1", ""),
            // auto + WSL 使用 + mirrored 网络：保持 loopback
            (
                "auto",
                wsl_used("workspace 'x'"),
                Some(true),
                "127.0.0.1",
                "mirrored",
            ),
            // auto + WSL 使用 + NAT（或未知）：开放全部网卡
            (
                "auto",
                wsl_used("launch history"),
                Some(false),
                "0.0.0.0",
                "",
            ),
            ("auto", wsl_used("launch history"), None, "0.0.0.0", ""),
            // 探测失败 fail-open
            (
                "auto",
                Some(Err("boom".to_string())),
                Some(true),
                "0.0.0.0",
                "fail-open",
            ),
        ];
        for (mode, wsl_usage, mirrored, host, reason) in cases {
            let decision = decide_bind(mode, wsl_usage, mirrored);
            assert_eq!(decision.host, host, "mode={mode} mirrored={mirrored:?}");
            assert!(
                decision.reason.contains(reason),
                "reason: {}",
                decision.reason
            );
        }
    }

    #[test]
    fn orchestrator_status_exposes_bounded_retry_then_terminal_failure() {
        let mut status = OrchestratorStatus::default();

        status.begin_attempt(1);
        status.record_bind_failure(1, "port occupied".to_string(), 1_000);

        assert_eq!(status.lifecycle, OrchestratorLifecycle::Binding);
        assert_eq!(status.attempt, Some(1));
        assert_eq!(status.last_error.as_deref(), Some("port occupied"));
        assert_eq!(
            status.next_retry_at,
            Some(1_000 + ORCHESTRATOR_BIND_RETRY_DELAYS_MS[0])
        );

        status.begin_attempt(ORCHESTRATOR_BIND_MAX_ATTEMPTS);
        status.record_bind_failure(
            ORCHESTRATOR_BIND_MAX_ATTEMPTS,
            "still occupied".to_string(),
            2_000,
        );

        assert_eq!(status.lifecycle, OrchestratorLifecycle::Failed);
        assert_eq!(status.attempt, Some(ORCHESTRATOR_BIND_MAX_ATTEMPTS));
        assert_eq!(status.last_error.as_deref(), Some("still occupied"));
        assert_eq!(status.next_retry_at, None);
    }

    #[test]
    fn orchestrator_ready_status_clears_transient_failure_details() {
        let mut status = OrchestratorStatus::default();
        status.begin_attempt(2);
        status.record_bind_failure(2, "temporary".to_string(), 5_000);

        status.mark_ready(47822);

        assert_eq!(status.lifecycle, OrchestratorLifecycle::Ready);
        assert_eq!(status.port, Some(47822));
        assert_eq!(status.attempt, None);
        assert_eq!(status.last_error, None);
        assert_eq!(status.next_retry_at, None);
    }

    #[test]
    fn orchestrator_status_serializes_frontend_field_names() {
        let mut status = OrchestratorStatus::default();
        status.begin_attempt(1);
        status.record_bind_failure(1, "occupied".to_string(), 10_000);

        let value = serde_json::to_value(status).expect("serialize orchestrator status");

        assert_eq!(value["lifecycle"], "binding");
        assert_eq!(value["attempt"], 1);
        assert_eq!(value["lastError"], "occupied");
        assert!(value["nextRetryAt"].is_number());
    }

    #[tokio::test]
    async fn orchestrator_retry_wait_is_cancelled_without_waiting_for_backoff() {
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let waiter = tokio::spawn(wait_for_bind_retry(
            cancel_rx,
            std::time::Duration::from_secs(60),
        ));

        cancel_tx.send(true).expect("send cancellation");

        assert!(!waiter.await.expect("join retry waiter"));
    }

    #[test]
    fn binding_loop_guard_allows_only_one_active_loop() {
        let active = Arc::new(AtomicBool::new(false));
        let first = BindingLoopGuard::acquire(active.clone()).expect("acquire first loop");

        assert!(BindingLoopGuard::acquire(active.clone()).is_none());

        drop(first);
        assert!(BindingLoopGuard::acquire(active).is_some());
    }

    #[test]
    fn parse_wsl_networking_mirrored_variants() {
        assert!(parse_wsl_networking_mirrored(
            "[wsl2]\nnetworkingMode=mirrored\n"
        ));
        assert!(parse_wsl_networking_mirrored(
            "[wsl2]\n networkingMode = Mirrored \n"
        ));
        assert!(!parse_wsl_networking_mirrored(
            "[wsl2]\n# networkingMode=mirrored\n"
        ));
        assert!(!parse_wsl_networking_mirrored("[wsl2]\nmemory=8GB\n"));
        assert!(!parse_wsl_networking_mirrored(
            "[wsl2]\nnetworkingMode=nat\n"
        ));
    }

    #[tokio::test]
    async fn orchestrator_listener_releases_fixed_port_after_drop() {
        let first = bind_non_inheritable_listener("127.0.0.1:0".parse().unwrap())
            .expect("bind first listener");
        let addr = first.local_addr().expect("first listener addr");

        drop(first);

        for attempt in 0..=20 {
            match bind_non_inheritable_listener(addr) {
                Ok(second) => {
                    assert_eq!(second.local_addr().expect("second listener addr"), addr);
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && attempt < 20 => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => panic!("rebind fixed port: {error}"),
            }
        }

        unreachable!("bounded listener rebind loop must return or panic");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn orchestrator_listener_handle_is_not_inheritable() {
        use std::os::windows::io::AsRawSocket;
        use windows::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};

        let listener =
            bind_non_inheritable_listener("127.0.0.1:0".parse().unwrap()).expect("bind listener");
        let handle = HANDLE(listener.as_raw_socket() as *mut std::ffi::c_void);
        let mut flags = 0;
        unsafe { GetHandleInformation(handle, &mut flags) }.expect("read listener handle flags");

        assert_eq!(flags & HANDLE_FLAG_INHERIT.0, 0);
    }

    #[test]
    fn default_dispatch_cwd_uses_remote_runtime_path_and_explicit_override_wins() {
        let ssh = ResolvedLaunchRuntime {
            kind: LaunchRuntimeKind::Ssh,
            ssh: Some(SshConnectionInfo {
                host: "host".into(),
                port: 22,
                user: Some("user".into()),
                remote_path: "/srv/project".into(),
                identity_file: None,
                machine_id: None,
                auth_method: None,
            }),
            ..local_runtime()
        };
        for project in ["ssh://user@host/srv/project", "D:/proxy"] {
            assert_eq!(
                resolve_runtime_launch_cwd(project, None, &ssh).unwrap(),
                "/srv/project"
            );
            assert_eq!(
                resolve_runtime_launch_cwd(project, Some("/srv/worktree"), &ssh).unwrap(),
                "/srv/worktree"
            );
        }
        assert!(resolve_runtime_launch_cwd("D:/proxy", Some("D:/wrong"), &ssh).is_err());
        let wsl = ResolvedLaunchRuntime {
            kind: LaunchRuntimeKind::Wsl,
            wsl: Some(WslLaunchInfo {
                distro: Some("Ubuntu".into()),
                remote_path: "/home/user/repo".into(),
                workspace_remote_path: None,
            }),
            ..local_runtime()
        };
        assert_eq!(
            resolve_runtime_launch_cwd("D:/proxy", None, &wsl).unwrap(),
            "/home/user/repo"
        );
        assert_eq!(
            resolve_runtime_launch_cwd("D:/proxy", Some("D:/worktree"), &wsl).unwrap(),
            "D:/worktree"
        );
        assert_eq!(
            resolve_runtime_launch_cwd("D:/project", None, &local_runtime()).unwrap(),
            "D:/project"
        );
    }

    #[test]
    fn launch_profile_mcp_tools_are_registered_with_safety_schema() {
        let router = McpToolHandler::tool_router();

        for name in [
            "dispatch_task",
            "get_task_dispatch",
            "list_launch_profiles",
            "create_runtime_config",
            "delete_launch_profile",
            "bind_workspace_launch_profile",
        ] {
            assert!(router.map.contains_key(name), "missing {name}");
        }

        let create = &router.map["create_runtime_config"].attr;
        assert!(create.input_schema["properties"]["yoloMode"].is_object());
        assert!(create
            .description
            .as_deref()
            .unwrap_or_default()
            .contains("allowMcpYoloProfiles"));

        let launch = &router.map["launch_task"].attr;
        assert!(launch.input_schema["properties"]["profileId"].is_object());
        assert!(launch.input_schema["properties"]["cwd"].is_object());
        assert!(launch.input_schema["properties"]["permissionMode"].is_object());

        let dispatch = &router.map["dispatch_task"].attr;
        assert!(dispatch.input_schema["properties"]["cliTool"].is_object());
        assert!(dispatch.input_schema["properties"]["parentBindingId"].is_object());
        assert!(dispatch.input_schema["properties"]["cwd"].is_object());
        assert!(dispatch.input_schema["properties"]["permissionMode"].is_object());
    }

    #[test]
    fn test_trigger_notification_metadata_schema_is_object() {
        let schema = serde_json::to_value(schemars::schema_for!(McpTriggerNotificationParams))
            .expect("serialize schema");
        let metadata_schema = &schema["properties"]["metadata"];

        assert!(metadata_schema.is_object());
        assert_ne!(metadata_schema, &serde_json::json!(true));
        assert_eq!(
            metadata_schema["type"],
            serde_json::json!(["object", "null"])
        );
        if let Some(required) = schema["required"].as_array() {
            assert!(!required
                .iter()
                .any(|field| field.as_str() == Some("metadata")));
        }
    }

    #[test]
    fn test_trigger_notification_schema_exposes_input_fields_as_optional() {
        let schema = serde_json::to_value(schemars::schema_for!(McpTriggerNotificationParams))
            .expect("serialize schema");
        let props = schema["properties"].as_object().expect("schema properties");
        for field in ["sessionId", "requiresInput", "inputPlaceholder"] {
            assert!(props.contains_key(field), "missing property {field}");
            if let Some(required) = schema["required"].as_array() {
                assert!(
                    !required.iter().any(|f| f.as_str() == Some(field)),
                    "{field} must stay optional"
                );
            }
        }
    }

    #[test]
    fn browser_agent_tools_are_registered_with_camel_case_tab_ids_and_risk_text() {
        let router = McpToolHandler::tool_router() + desktop_tool_router();
        for name in [
            "browser_navigate",
            "browser_evaluate",
            "browser_screenshot",
            "browser_click",
            "browser_snapshot",
            "browser_fill",
            "browser_press_key",
            "browser_scroll",
            "browser_click_element",
            "browser_close",
        ] {
            let route = router
                .map
                .get(name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert!(route.attr.input_schema["properties"]["tabId"].is_object());
        }

        let description = router.map["browser_evaluate"]
            .attr
            .description
            .as_deref()
            .unwrap_or_default();
        assert!(description.contains("任意 JavaScript"));
        assert!(description.contains("64 KiB"));
        for name in [
            "open_browser_tab",
            "browser_list_tabs",
            "browser_navigate",
            "browser_snapshot",
            "browser_fill",
            "browser_press_key",
            "browser_scroll",
            "browser_click_element",
            "browser_screenshot",
            "browser_close",
        ] {
            assert!(
                CORE_MCP_TOOLS.contains(&name),
                "browser tool missing from shared CLI/Agent surface: {name}"
            );
        }
    }
}
