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
#[path = "orchestrator_service/ui/browser_tools.rs"]
mod browser_tools;
#[path = "orchestrator_service/create_worktree.rs"]
mod create_worktree;
#[path = "orchestrator_service/admin/cursor_bridge_tools.rs"]
mod cursor_bridge_tools;
#[path = "orchestrator_service/collaboration/directives.rs"]
mod directives;
#[path = "orchestrator_service/dispatch/dispatch.rs"]
mod dispatch;
#[path = "orchestrator_service/dispatch_attribution.rs"]
mod dispatch_attribution;
#[path = "orchestrator_service/dispatch_retry.rs"]
mod dispatch_retry;
#[cfg(test)]
#[path = "orchestrator_service/dispatch/dispatch_tools_tests.rs"]
mod dispatch_tools_tests;
#[path = "orchestrator_service/ui/files_panes.rs"]
mod files_panes;
#[path = "orchestrator_service/github_tools.rs"]
mod github_tools;
#[path = "orchestrator_service/session/history_tools.rs"]
mod history_tools;
#[path = "orchestrator_service/session/io_tools.rs"]
mod io_tools;
#[path = "orchestrator_service/session/launch.rs"]
mod launch;
#[path = "orchestrator_service/admin/launch_profile_tools.rs"]
mod launch_profile_tools;
#[path = "orchestrator_service/session/launch_prompt.rs"]
mod launch_prompt;
#[path = "orchestrator_service/session/launch_runtime.rs"]
mod launch_runtime;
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
#[path = "orchestrator_service/mcp/params_collaboration.rs"]
mod params_collaboration;
#[path = "orchestrator_service/mcp/params_dispatch.rs"]
mod params_dispatch;
#[path = "orchestrator_service/mcp/params_session.rs"]
mod params_session;
#[path = "orchestrator_service/pending_approval.rs"]
pub(crate) mod pending_approval;
#[path = "orchestrator_service/collaboration/plan_tools.rs"]
mod plan_tools;
#[path = "orchestrator_service/ports.rs"]
pub(crate) mod ports;
#[cfg(test)]
#[path = "orchestrator_service/refactor_guard_tests.rs"]
mod refactor_guard_tests;
#[path = "orchestrator_service/replay_account.rs"]
mod replay_account;
#[path = "orchestrator_service/report_delivery_cache.rs"]
mod report_delivery_cache;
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
use browser_tools::*;
use directives::*;
pub use directives::{PendingDirective, PendingDirectiveMap};
use files_panes::*;
use io_tools::*;
use launch_profile_tools::*;
use launch_runtime::*;
pub use lifecycle::*;
use ports::events;
#[path = "orchestrator_service/workflow_tools.rs"]
mod workflow_tools;
use dispatch::*;
use launch::*;
use launch_prompt::*;
use open_terminal_tab::McpOpenTerminalTabParams;
use params_collaboration::*;
use params_dispatch::*;
use params_session::*;
use report_delivery_cache::{FailedReportCache, ReportDeliveryKey, SentReportCache};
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
use crate::models::{
    CliTool, LaunchProfile, LaunchProfileDraft, LaunchProfileMcpMode, LaunchProfileMcpPolicy,
    LaunchProfilePreviewRequest, LaunchProfileResolution, LaunchProfileSkillMode,
    LaunchProfileSkillPolicy, LaunchProviderSelection, SshConnectionInfo, Workspace,
    WorkspaceLaunchEnvironment, WslLaunchInfo,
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
use cc_cli_adapters::{normalize_cli_command, CliToolRegistry, CORE_MCP_TOOLS};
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
use cc_panes_core::utils::{mint_birth_anchors, project_identity_key, simplify_path_str};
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
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tracing::{debug, error, info, warn};

// ============ 数据模型 ============

/// 前端事件 payload
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorLaunchEvent {
    pub task_id: String,
    pub session_id: String,
    pub project_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_cwd: Option<String>,
    pub project_id: String,
    pub workspace_name: Option<String>,
    pub provider_id: Option<String>,
    /// 实际用的供应商账号；前端 tab 原样记下，之后恢复 / 续接回到同一个账号。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub provider_selection: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_profile_id: Option<String>,
    pub workspace_path: Option<String>,
    pub title: Option<String>,
    pub resume_id: Option<String>,
    pub pane_id: Option<String>,
    pub layout_id: Option<String>,
    pub layout_name: Option<String>,
    /// 出生锚点：本次派发**预先分配**的 tab / terminal-pane id，前端必须原样采用
    /// （不要自己 `generateId`）。它们已写进 daemon 的不可变出生凭证，两侧一致
    /// 才能让会话在 app 重启后被自动接管；前端另起 id 会让凭证锚点对不上真实窗格。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_pane_id: Option<String>,
    pub cli_tool: Option<String>,
    pub runtime_kind: String,
    pub runtime_source: String,
    pub notice: Option<String>,
    pub wsl: Option<WslLaunchInfo>,
    pub ssh: Option<SshConnectionInfo>,
    /// 新会话落位方式：`"beside"`（默认，调用者 pane 旁边分屏）| `"tab"`（调用者 pane 标签页）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    /// 调用方（caller）所在 PTY 会话 id。
    /// 仅当本次 launch_task 由某个已知 Claude 实例发起、且能解析出其 launchId
    /// 时才会被设置；前端据此在已有 tab 中找到父 tab，给新建 tab 设置
    /// `parentTabId`，从而渲染层级编号 `#N.M`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
}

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

/// axum 路由共享状态
#[derive(Clone)]
pub struct AppState {
    retry_gate: Arc<dispatch_retry::RetryGate>,
    /// 共享句柄：「更换令牌」后旧令牌在下一个请求即失效。
    pub token: crate::services::OrchestratorToken,
    /// cc-panes-web 代理专用的桥令牌（不注入任何会话，见 `bridge_auth`）。
    pub bridge_token: crate::services::OrchestratorToken,
    pub started_at: u64,
    pub local_terminal_service: Arc<TerminalService>,
    pub terminal_backend: Arc<TerminalBackendState>,
    /// launch_task / runner 创建的会话也必须写出生凭证，否则 app 重启后被
    /// identity-mismatch 永久拦下（实测缺凭证会话里绝大多数是 launch_task 派发的 worker）。
    pub session_restore_service: Arc<SessionRestoreService>,
    pub provider_service: Arc<ProviderService>,
    pub launch_profile_service: Arc<LaunchProfileService>,
    pub shared_mcp_service: Arc<SharedMcpService>,
    pub mcp_config_service: Arc<crate::services::McpConfigService>,
    pub project_service: Arc<ProjectService>,
    pub workspace_service: Arc<WorkspaceService>,
    pub ssh_machine_service: Arc<SshMachineService>,
    pub todo_service: Arc<TodoService>,
    pub memory_service: Arc<MemoryService>,
    pub task_binding_service: Arc<crate::services::TaskBindingService>,
    pub task_queue_service: Arc<TaskQueueService>,
    pub spec_service: Arc<SpecService>,
    pub skill_service: Arc<SkillService>,
    pub external_skill_registry: Arc<ExternalSkillRegistry>,
    pub launch_history_service: Arc<LaunchHistoryService>,
    pub history_watch_manager: Arc<cc_panes_core::services::HistoryWatchManager>,
    pub notification_service: Arc<NotificationService>,
    pub ccchan_service: Arc<CCChanService>,
    pub settings_service: Arc<SettingsService>,
    pub plan_archive_service: Arc<crate::services::PlanArchiveService>,
    /// Runner Registry：项目运行实例 + 端口/PID 跟踪
    pub runner_service: Arc<cc_panes_core::services::RunnerService>,
    /// dsh 实例注册表：dsh leader 的回执投递要按 workspaceKey 实时解析端口
    pub dsh_service: Arc<cc_panes_core::services::DshService>,
    pub start_locks: Arc<StartLocks>,
    /// hook 驱动的会话状态机（阶段 2.2 引入）
    pub session_state_machine: Arc<cc_panes_core::services::SessionStateMachine>,
    /// 前端事件与往返查询端口（阶段 2.1）；生产实现 `ports::TauriUi`。
    pub(crate) ui: Arc<dyn ports::OrchestratorUi>,
    /// 桌面通知端口（阶段 2.2）；生产实现 `ports::TauriNotifier`。
    pub(crate) notifier: Arc<dyn ports::OrchestratorNotifier>,
    /// 惰性服务解析器（阶段 2.3），替代原来的 `AppHandle::try_state`。
    pub(crate) late_services: ports::LateServices,
    /// 建会话 + launch-history backfill 的 Tauri 边界（阶段 2.4）。
    session_creator: Arc<dyn SessionCreator>,
    /// 内置浏览器（`BrowserTabManager` + 原生 webview）的 Tauri 边界（阶段 2.5）。
    browser_control: Arc<dyn BrowserControl>,
    pub app_paths: Arc<AppPaths>,
    pub tasks: Arc<Mutex<HashMap<String, TaskStatus>>>,
    /// REST 分端点限流（每端点一个滑动窗口桶）
    pub last_request_times: Arc<RestRateLimiter>,
    /// 前端查询的 pending 请求（request_id → oneshot 发送端）
    pub pending_queries: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<String>>>>,
    /// leader busy 时排队的 worker report（key = leader 的 PTY session_id），
    /// leader 状态跃迁回 Idle 时由状态机 listener 补投
    pub pending_worker_reports: Arc<Mutex<PendingReportMap>>,
    report_delivery_locks: Arc<ReportDeliveryLocks>,
    sent_report_keys: Arc<Mutex<SentReportCache>>,
    /// 已发射的 report 失败键，避免 leader 清理与发送失败并发时重复发事件。
    pub failed_report_events: Arc<Mutex<FailedReportCache>>,
    /// 目标会话 busy 时排队的通用 directive（key = 目标 PTY session_id）。
    pub pending_directives: Arc<Mutex<PendingDirectiveMap>>,
    directive_delivery_locks: Arc<DirectiveDeliveryLocks>,
    pub pipe_event_service: Arc<PipeEventService>,
    pub cursor_bridge_hub: Arc<CursorBridgeHub>,
    /// 活跃面板集：持有事件环与当前持有者，进程内生命周期。
    ai_panels: Arc<Mutex<AiPanelRegistry>>,
    /// 面板历史：跨重启持久化，按工作空间分组，只由用户显式删除。
    ai_panel_repo: Arc<cc_panes_core::repository::AiPanelRepository>,
    /// MCP 工具调用计数（docs/89 §5）：只计数不记内容，fire-and-forget 落本机 data.db。
    mcp_tool_call_stats_repo: Arc<cc_panes_core::repository::McpToolCallStatsRepository>,
}

async fn backend_call_for_state<T, F>(
    terminal_backend: Arc<TerminalBackendState>,
    operation: F,
) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn TerminalBackend>) -> cc_panes_core::utils::AppResult<T> + Send + 'static,
{
    let backend = terminal_backend.backend();
    tokio::task::spawn_blocking(move || operation(backend))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

async fn backend_call<T, F>(state: &AppState, operation: F) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn TerminalBackend>) -> cc_panes_core::utils::AppResult<T> + Send + 'static,
{
    backend_call_for_state(state.terminal_backend.clone(), operation).await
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
        }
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

    /// 启动 HTTP + MCP 服务器（在 tokio runtime 中运行）
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &self,
        local_terminal_service: Arc<TerminalService>,
        terminal_backend: Arc<TerminalBackendState>,
        session_restore_service: Arc<SessionRestoreService>,
        provider_service: Arc<ProviderService>,
        launch_profile_service: Arc<LaunchProfileService>,
        shared_mcp_service: Arc<SharedMcpService>,
        mcp_config_service: Arc<crate::services::McpConfigService>,
        project_service: Arc<ProjectService>,
        workspace_service: Arc<WorkspaceService>,
        ssh_machine_service: Arc<SshMachineService>,
        todo_service: Arc<TodoService>,
        memory_service: Arc<MemoryService>,
        task_binding_service: Arc<crate::services::TaskBindingService>,
        task_queue_service: Arc<TaskQueueService>,
        spec_service: Arc<SpecService>,
        skill_service: Arc<SkillService>,
        external_skill_registry: Arc<ExternalSkillRegistry>,
        launch_history_service: Arc<LaunchHistoryService>,
        history_watch_manager: Arc<cc_panes_core::services::HistoryWatchManager>,
        notification_service: Arc<NotificationService>,
        ccchan_service: Arc<CCChanService>,
        settings_service: Arc<SettingsService>,
        plan_archive_service: Arc<crate::services::PlanArchiveService>,
        runner_service: Arc<cc_panes_core::services::RunnerService>,
        dsh_service: Arc<cc_panes_core::services::DshService>,
        ai_panel_repo: Arc<cc_panes_core::repository::AiPanelRepository>,
        mcp_tool_call_stats_repo: Arc<cc_panes_core::repository::McpToolCallStatsRepository>,
        turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
        start_locks: Arc<StartLocks>,
        app_handle: AppHandle,
        app_paths: Arc<AppPaths>,
    ) -> Result<()> {
        let Some(binding_loop_guard) = BindingLoopGuard::acquire(self.binding_loop_active.clone())
        else {
            warn!("[orchestrator] binding loop already active; duplicate start ignored");
            return Ok(());
        };

        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        *self
            .cancel_tx
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(cancel_tx);
        let app_paths_for_config = app_paths.clone();

        let bind = resolve_bind_decision(
            &settings_service,
            &workspace_service,
            &launch_history_service,
        );
        info!(
            "[orchestrator] bind decision: host={} mode={} ({})",
            bind.host, bind.mode, bind.reason
        );
        let ui: Arc<dyn ports::OrchestratorUi> = Arc::new(ports::TauriUi::new(
            app_handle.clone(),
            self.pending_queries.clone(),
            ccchan_service.clone(),
        ));
        let notifier: Arc<dyn ports::OrchestratorNotifier> = Arc::new(ports::TauriNotifier::new(
            app_handle.clone(),
            notification_service.clone(),
            settings_service.clone(),
        ));
        update_orchestrator_status(&self.status, ui.as_ref(), |status| {
            status.bind = Some(bind.clone());
            status.port = None;
            status.lifecycle = OrchestratorLifecycle::Binding;
            status.attempt = None;
            status.last_error = None;
            status.next_retry_at = None;
        });
        let bind_host = bind.host;
        // 登记簿按工作空间分目录（docs/98），每个工作空间一个共享实例（一把锁）。lib.rs 已
        // manage 了 hub 供 resume_binding_service 写回 resumeChatId；这里取同一份，拿不到才自建。
        let late_services = ports::LateServices::from_tauri(&app_handle);
        let cursor_bridge_hub = late_services
            .cursor_bridge_hub
            .get()
            .unwrap_or_else(|| Arc::new(CursorBridgeHub::new(app_paths.clone())));
        let state = AppState {
            retry_gate: self.retry_gate.clone(),
            token: self.token.clone(),
            bridge_token: self.bridge_token.clone(),
            started_at: self.started_at,
            local_terminal_service,
            terminal_backend,
            session_restore_service,
            provider_service,
            launch_profile_service,
            shared_mcp_service,
            mcp_config_service,
            project_service,
            workspace_service,
            ssh_machine_service,
            todo_service,
            memory_service,
            task_binding_service,
            task_queue_service,
            spec_service,
            skill_service,
            external_skill_registry,
            launch_history_service,
            history_watch_manager,
            notification_service,
            ccchan_service,
            settings_service,
            plan_archive_service,
            runner_service,
            dsh_service,
            start_locks,
            session_state_machine: self.session_state_machine.clone(),
            ui,
            notifier,
            late_services,
            session_creator: Arc::new(TauriSessionCreator::new(app_handle.clone())),
            browser_control: Arc::new(TauriBrowserControl::new(app_handle.clone())),
            app_paths,
            tasks: Arc::new(Mutex::new(HashMap::new())),
            last_request_times: Arc::new(RestRateLimiter::new()),
            pending_queries: self.pending_queries.clone(),
            pending_worker_reports: self.pending_worker_reports.clone(),
            report_delivery_locks: self.report_delivery_locks.clone(),
            sent_report_keys: self.sent_report_keys.clone(),
            failed_report_events: self.failed_report_events.clone(),
            pending_directives: self.pending_directives.clone(),
            directive_delivery_locks: self.directive_delivery_locks.clone(),
            pipe_event_service: Arc::new(PipeEventService::new(Arc::new(
                crate::emitter::TauriEmitter::new(app_handle.clone()),
            ))),
            cursor_bridge_hub,
            ai_panels: self.ai_panels.clone(),
            ai_panel_repo,
            mcp_tool_call_stats_repo,
        };

        // 状态机 listener：状态回写 + 通知，然后 worker report 补投（顺序见
        // `install_transition_listeners`）。
        install_transition_listeners(
            &state,
            turn_notify_registry,
            Arc::new(|task| {
                tauri::async_runtime::spawn(task);
            }),
        );

        let listen_port = self.listen_port;
        let token = self.token.current();
        let bridge_token = self.bridge_token.current();
        let started_at = self.started_at;
        let status = self.status.clone();
        let status_for_spawn_error = status.clone();
        let ui_for_status = state.ui.clone();
        let ui_for_spawn_error = ui_for_status.clone();

        // The setup thread must not wait through the whole backoff window: the WebView
        // needs to mount so users can see binding/failed state while retries continue.
        let spawn_result = std::thread::Builder::new()
            .name("cc-panes-orchestrator".to_string())
            .spawn(move || {
                let _binding_loop_guard = binding_loop_guard;
                info!("[orchestrator] Creating dedicated tokio runtime (2 worker threads)...");
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        info!("[orchestrator] Tokio runtime created successfully");
                        rt
                    }
                    Err(e) => {
                        error!("[orchestrator] Failed to create tokio runtime: {}", e);
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.mark_failed(format!("Orchestrator runtime 创建失败：{e}"))
                        });
                        return;
                    }
                };

                rt.block_on(async move {
                    let listener = loop {
                        if *cancel_rx.borrow() {
                            info!("[orchestrator] binding cancelled before next attempt");
                            return;
                        }

                        let attempt = status
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .attempt
                            .unwrap_or(0)
                            .saturating_add(1);
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.begin_attempt(attempt);
                        });

                        match bind_fixed_port(&bind_host, listen_port) {
                            Ok(listener) => break listener,
                            Err(message) => {
                                error!(
                                    "[orchestrator] bind attempt {}/{} failed: {}",
                                    attempt, ORCHESTRATOR_BIND_MAX_ATTEMPTS, message
                                );
                                update_orchestrator_status(
                                    &status,
                                    ui_for_status.as_ref(),
                                    |current| {
                                        current.record_bind_failure(
                                            attempt,
                                            message,
                                            unix_time_millis(),
                                        );
                                    },
                                );
                                if attempt >= ORCHESTRATOR_BIND_MAX_ATTEMPTS {
                                    return;
                                }
                                let delay = std::time::Duration::from_millis(
                                    ORCHESTRATOR_BIND_RETRY_DELAYS_MS[(attempt - 1) as usize],
                                );
                                if !wait_for_bind_retry(cancel_rx.clone(), delay).await {
                                    info!("[orchestrator] binding retry cancelled");
                                    return;
                                }
                            }
                        }
                    };

                    let addr = match listener.local_addr() {
                        Ok(addr) => addr,
                        Err(error) => {
                            let message = format!("Orchestrator 无法读取监听地址：{error}");
                            error!("[orchestrator] {message}");
                            update_orchestrator_status(
                                &status,
                                ui_for_status.as_ref(),
                                |current| current.mark_failed(message),
                            );
                            return;
                        }
                    };
                    let port = addr.port();
                    info!(
                        "[orchestrator] HTTP + MCP server listening on {}:{}",
                        bind_host, port
                    );

                    let config = serde_json::json!({
                        "service": "cc-panes-orchestrator",
                        "pid": std::process::id(),
                        "startedAt": started_at,
                        "mcpServers": {
                            "ccpanes": {
                                "type": "http",
                                "url": format!("http://127.0.0.1:{}/mcp?token={}", port, token),
                                "headers": {
                                    "Authorization": format!("Bearer {}", token)
                                }
                            }
                        },
                        // cc-panes-web 代理专用（不注入会话）：只有它能声明请求来源。
                        "bridge": { "token": bridge_token }
                    });
                    let config_path = app_paths_for_config
                        .data_dir()
                        .join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
                    match cc_panes_core::utils::orchestrator_manifest_lifecycle::publish(
                        app_paths_for_config.data_dir(),
                        config,
                    ) {
                        Ok(_) => info!(
                            "[orchestrator] MCP config written to {}",
                            config_path.display()
                        ),
                        Err(error) => {
                            error!("[orchestrator] Failed to write MCP config: {}", error);
                            update_orchestrator_status(
                                &status,
                                ui_for_status.as_ref(),
                                |current| {
                                    current.mark_failed(format!(
                                        "Orchestrator endpoint publication failed: {error}"
                                    ))
                                },
                            );
                            return;
                        }
                    }

                    // Do not advertise a cached endpoint until its manifest is durable.
                    state
                        .local_terminal_service
                        .set_orchestrator_info(port, token.clone());

                    update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                        current.mark_ready(port);
                    });

                    let level_scan_state = ReportRuntime::from_app_state(&state);
                    let directive_runtime = DirectiveRuntime::from_app_state(&state);
                    let directive_transitions = state.session_state_machine.subscribe_transitions();
                    let heavy_jobs = heavy_job_gate_or_passthrough(&state);
                    heavy_jobs.spawn_reaper();
                    let workflow_driver =
                        workflow_tools::spawn_workflow_driver(state.clone(), cancel_rx.clone());
                    let supervision = worker_supervision::install(state.clone());
                    // 四个桥子路由的 State 要 `AppHandle`：在组合根里构造，凭证与原来一样取自
                    // AppState 的两枚令牌（同一份 Arc，轮换可见）。
                    let bridge_creds = bridge_credentials(&state);
                    let bridge = BridgeSubRouters {
                        acp: crate::services::acp_bridge_routes::router(
                            crate::services::acp_bridge_routes::AcpBridgeState::new(
                                bridge_creds.clone(),
                                app_handle.clone(),
                            ),
                        ),
                        mesh: crate::services::bot_mesh::routes::router(
                            crate::services::bot_mesh::routes::MeshRouteState::new(
                                bridge_creds.clone(),
                                app_handle.clone(),
                            ),
                        ),
                        automations: crate::services::automation_routes::router(
                            crate::services::automation_routes::AutomationRouteState::new(
                                bridge_creds.clone(),
                                app_handle.clone(),
                            ),
                        ),
                        provider_export: crate::services::provider_export_routes::router(
                            crate::services::provider_export_routes::ProviderExportRouteState::new(
                                bridge_creds,
                                app_handle,
                            ),
                        ),
                    };
                    let app = build_router(state, heavy_jobs, bridge);

                    tokio::spawn(run_pending_report_level_scan(level_scan_state));
                    tokio::spawn(run_pending_directive_level_scan(directive_runtime.clone()));
                    tokio::spawn(run_pending_directive_transition_consumer(
                        directive_runtime,
                        directive_transitions,
                    ));

                    // 启动服务器
                    info!("[orchestrator] axum::serve starting...");
                    let serve_result = axum::serve(listener, app)
                        .with_graceful_shutdown(wait_for_orchestrator_shutdown(cancel_rx.clone()))
                        .await;
                    if let Some(driver) = workflow_driver {
                        driver.abort();
                    }
                    for task in supervision {
                        task.abort();
                    }
                    let cancelled = *cancel_rx.borrow();
                    if let Err(error) =
                        cc_panes_core::utils::orchestrator_manifest_lifecycle::retire(
                            app_paths_for_config.data_dir(),
                            std::process::id(),
                            started_at,
                        )
                    {
                        warn!("[orchestrator] Could not retire owned endpoint: {error}");
                    }
                    if let Err(ref error) = serve_result {
                        error!("[orchestrator] Server error: {}", error);
                    }
                    if cancelled {
                        info!("[orchestrator] server stopped after application shutdown");
                    } else {
                        let message = serve_result
                            .as_ref()
                            .err()
                            .map(|error| format!("Orchestrator server 已停止：{error}"))
                            .unwrap_or_else(|| "Orchestrator server 意外停止".to_string());
                        warn!("[orchestrator] {message}");
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.mark_failed(message)
                        });
                    }
                });
                warn!("[orchestrator] rt.block_on returned — runtime thread exiting");
            });

        if let Err(error) = spawn_result {
            let message = format!("Orchestrator 启动线程创建失败：{error}");
            update_orchestrator_status(
                &status_for_spawn_error,
                ui_for_spawn_error.as_ref(),
                |current| current.mark_failed(message.clone()),
            );
            return Err(anyhow::anyhow!(message));
        }

        Ok(())
    }
}

/// W8 门禁状态由 lib.rs manage（带设置 / 台账 / 事件）；拿不到就挂一个
/// 永远透传的替身，路由存在但不生效，ctl 侧表现为"门禁关"。
fn heavy_job_gate_or_passthrough(state: &AppState) -> Arc<crate::services::HeavyJobGateState> {
    state.late_services.heavy_job_gate.get().unwrap_or_else(|| {
        warn!("[orchestrator] heavy job gate state missing; routes passthrough");
        Arc::new(crate::services::HeavyJobGateState::new(
            state.token.clone(),
            Arc::new(crate::services::heavy_job_routes::DisabledHeavyJobEnvironment),
        ))
    })
}

/// 按固定顺序注册 `start()` 的两个状态机 listener：先 [`subscribe_status_notification_listener`]
/// （状态回写 + 通知），再 [`subscribe_worker_report_flush_listener`]（补投依赖前者已回写的状态）。
/// `spawn` 同时用于长工具复查定时器与补投任务。
fn install_transition_listeners(
    state: &AppState,
    turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
    spawn: TimerSpawner,
) {
    subscribe_status_notification_listener(state, turn_notify_registry, spawn.clone());
    subscribe_worker_report_flush_listener(state, spawn);
}

/// 长工具复查定时器的派发方式：生产是 `tauri::async_runtime::spawn`（listener 在 hook/PTY 线程
/// 同步回调，不一定在 tokio 上下文里），测试换成测试运行时的句柄以便用暂停时钟。
/// worker report 补投 listener 的补投任务也经它派发。
type TimerSpawner = Arc<dyn Fn(Pin<Box<dyn Future<Output = ()> + Send>>) + Send + Sync>;

/// 把 SessionStateMachine 的状态跃迁桥接到通知端口（阶段 2.6 起从 `start()` 抽出，只为可测）。
///
/// 注册一个 listener：每次状态跃迁
///   (a) 写回 TerminalService::apply_hook_status → 让 status Mutex + emit
///       TERMINAL_STATUS 事件给前端看到新状态（这是端到端能通的关键，修 P0）
///   (b) 判断要不要发通知（NotificationService）
/// listener 闭包持有 notify_popup 解析器 / notifier / terminal_service
/// 的 Arc / clone。
///
/// 必须先于 worker report 补投 listener 注册（`SessionStateMachine` 按注册顺序遍历）。
fn subscribe_status_notification_listener(
    state: &AppState,
    turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
    spawn_timer: TimerSpawner,
) {
    let notify_popup = state.late_services.notify_popup.clone();
    let notifier = state.notifier.clone();
    // 走 backend：daemon 模式下会话在 daemon 进程，状态回写必须打到 daemon，
    // 否则前端桥接轮询 get_session_status 看不到 hook 细分状态（Thinking/ToolRunning…）。
    let backend_for_status = state.terminal_backend.backend();
    let runner_svc_listener = state.runner_service.clone();
    let state_machine_for_timer = state.session_state_machine.clone();
    let turn_notify_for_listener = turn_notify_registry;
    state.session_state_machine.subscribe(Arc::new(
        move |transition: &cc_panes_core::services::StateTransition| {
            use cc_panes_core::services::terminal_service::SessionStatus;

            // 第一步：写回 TerminalSession.status + emit TERMINAL_STATUS
            let _ = backend_for_status
                .apply_hook_status(&transition.pty_session_id, transition.to);

            // turn_notify 标记失效：进入忙碌态 = 下一轮开始，上一轮的
            // 「已富通知」标记作废（覆盖计划口径的 Idle→忙碌，也覆盖
            // WaitingInput→忙碌等续跑路径；clear 不存在的标记是 no-op）。
            if transition.to.is_busy() {
                turn_notify_for_listener.clear(&transition.pty_session_id);
            }

            // 通知卡片的「耗时」：进入忙碌态起表；从等待输入 / 忙碌态继续算同一轮。
            if let Some(popup) = notify_popup.get() {
                let continues_turn = transition.from.is_busy()
                    || matches!(transition.from, SessionStatus::WaitingInput);
                popup.note_transition(
                    &transition.pty_session_id,
                    continues_turn,
                    transition.to.is_busy(),
                );
                if matches!(transition.to, SessionStatus::Exited) {
                    popup.forget_session(&transition.pty_session_id);
                }
            }

            // 第二步：按状态决定通知 / 启动 timer
            match &transition.to {
                SessionStatus::Idle => {
                    // AI 本轮已通过 trigger_notification 发过富摘要 → 桌面兜底
                    // "✅ Completed" 跳过（去重契约见 turn_notify_registry.rs）
                    if turn_notify_for_listener
                        .is_marked(&transition.pty_session_id)
                        .is_some()
                    {
                        tracing::debug!(
                            session_id = %transition.pty_session_id,
                            "turn_end desktop fallback skipped: rich AI notification already sent this turn"
                        );
                        return;
                    }
                    // TurnEnd → Idle："✅ 完成"
                    notifier.turn_end(
                        &transition.pty_session_id,
                        transition.turn_seq,
                        None, // 摘要在未来阶段从 transcript 读取
                        None,
                    );
                }
                SessionStatus::WaitingInput => {
                    // hook 上报 WaitingInput → "🟡 需授权"
                    notifier.waiting_input(
                        &transition.pty_session_id,
                        None,
                    );
                }
                SessionStatus::Error => {
                    notifier.error(
                        &transition.pty_session_id,
                        transition.error_type.as_deref(),
                        None,
                    );
                }
                SessionStatus::Exited => {
                    if transition.trigger_event == "pty-exit" {
                        if let Err(e) = runner_svc_listener
                            .mark_exited_by_session(&transition.pty_session_id, None)
                        {
                            tracing::warn!(
                                session_id = %transition.pty_session_id,
                                err = %e,
                                "runner mark_exited_by_session failed for pty-exit"
                            );
                        }
                        return;
                    }
                    // 通过 SessionEnd hook 进入 → 默认 exit_code = 0
                    // PTY 自然退出由 terminal_service 单独负责（见现有 notify_session_exited）
                    notifier.session_exited(
                        &transition.pty_session_id,
                        0,
                        None,
                    );
                    // Runner Registry：若该 session 关联了 active runner instance，
                    // 把它从 running 标记为 exited（避免下次 plan_runner_launch 把它
                    // 误算成"自身上次残留"）
                    if let Err(e) = runner_svc_listener
                        .mark_exited_by_session(&transition.pty_session_id, Some(0))
                    {
                        tracing::debug!(
                            session_id = %transition.pty_session_id,
                            err = %e,
                            "runner mark_exited_by_session failed"
                        );
                    }
                }
                // ============ 阶段 2.7：长工具 60s timer ============
                //
                // 进入 ToolRunning 时：spawn tokio task 等 60s；到时通过状态机 snapshot
                // 判断 (session, tool_use_id) 是否仍是同一个 ToolRunning。若是，发通知；
                // 否则该工具已结束，自然过期。不需要显式取消机制。
                SessionStatus::ToolRunning => {
                    let session_id = transition.pty_session_id.clone();
                    let tool_use_id = transition.tool_use_id.clone();
                    let tool_name = transition
                        .tool_name
                        .clone()
                        .unwrap_or_else(|| "tool".to_string());
                    let notifier2 = notifier.clone();
                    let sm = state_machine_for_timer.clone();
                    spawn_timer(Box::pin(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                        let Some(snap) = sm.snapshot(&session_id) else {
                            return;
                        };
                        // 仍在 ToolRunning 且 tool_use_id 未变
                        let still_running =
                            matches!(snap.status, SessionStatus::ToolRunning)
                                && snap.current_tool_use_id == tool_use_id;
                        if !still_running {
                            return;
                        }
                        notifier2.slow_tool(
                            &session_id,
                            &tool_name,
                            tool_use_id.as_deref(),
                            60,
                            None,
                        );
                    }));
                }
                _ => {}
            }
        },
    ));
}

/// worker report 补投 listener（批次 4 从 `start()` 抽出，只为可测）：leader 回到可投递状态时
/// 把排队的 worker report 补投过去；leader 报错 / 退出时清掉队列并推事件。
///
/// 必须注册在 [`subscribe_status_notification_listener`] **之后**（SessionStateMachine 按注册顺序
/// 遍历）：补投里 send_worker_report_to_leader 会重读 get_all_status，依赖前一个 listener
/// 的 apply_hook_status 先把新状态写回 TerminalService。
/// 回调在 hook/PTY 线程同步执行：这里只做锁内 O(1) 检查 + spawn，重活在异步任务里；
/// `spawn_flush` 生产是 `tauri::async_runtime::spawn`，测试换成测试运行时的句柄。
fn subscribe_worker_report_flush_listener(state: &AppState, spawn_flush: TimerSpawner) {
    let state_for_flush = ReportRuntime::from_app_state(state);
    state.session_state_machine.subscribe(Arc::new(
        move |transition: &cc_panes_core::services::StateTransition| match pending_flush_action(
            transition.to,
        ) {
            PendingFlushAction::Flush => {
                let has_pending = {
                    let map = state_for_flush
                        .pending_worker_reports
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    map.get(&transition.pty_session_id)
                        .is_some_and(|queue| !queue.is_empty())
                };
                if has_pending {
                    let flush_state = state_for_flush.clone();
                    let sid = transition.pty_session_id.clone();
                    spawn_flush(Box::pin(flush_pending_reports(flush_state, sid)));
                }
            }
            PendingFlushAction::Clear => {
                let dropped = clear_pending_reports_and_emit(
                    &state_for_flush,
                    &transition.pty_session_id,
                    match transition.to {
                        SessionStatus::Error => "leader-error",
                        SessionStatus::Exited => "leader-exited",
                        _ => "leader-unavailable",
                    },
                );
                if dropped > 0 {
                    warn!(
                        session_id = %transition.pty_session_id,
                        to = ?transition.to,
                        dropped,
                        "leader session terminated; dropped pending worker reports"
                    );
                }
            }
            PendingFlushAction::None => {}
        },
    ));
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
        Self {
            state,
            tool_router: Self::router_for_surface(surface),
            surface,
        }
    }

    /// 某个工具面实际暴露的路由（纯函数，生产与拆分护栏共用同一推导）：
    /// Full = 全量；Core = 全量减去不在 [`CORE_MCP_TOOLS`] 里的。
    fn router_for_surface(surface: McpSurface) -> ToolRouter<Self> {
        let mut tool_router = Self::tool_router();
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
            + Self::browser_tool_router()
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
            + Self::mesh_tool_router()
            + Self::bot_tool_router()
            + Self::github_tool_router()
            + Self::ui_files_tool_router()
            + Self::history_tool_router()
            + Self::session_io_tool_router()
            + Self::binding_tool_router()
            + Self::plan_tool_router()
    }
}

// ============ 路径白名单 ============

/// Canonical project identity key used by registration and runtime lookups.
fn normalize_path(p: &str) -> String {
    project_identity_key(p)
}

fn registered_path_matches(registered: &str, requested: &str) -> bool {
    normalize_path(registered) == normalize_path(requested)
}

fn mark_project_path_seen(seen: &mut HashSet<String>, path: &str) -> bool {
    seen.insert(normalize_path(path))
}

/// 检查项目路径是否在已注册列表中（DB 项目 + 工作空间项目）
fn is_project_registered(state: &AppState, path: &str) -> bool {
    // 1. 查 DB projects 表
    if let Ok(projects) = state.project_service.list_projects() {
        if projects
            .iter()
            .any(|p| registered_path_matches(&p.path, path))
        {
            return true;
        }
    }

    // 2. 查工作空间项目
    if let Ok(workspaces) = state.workspace_service.list_workspaces() {
        for ws in &workspaces {
            if ws
                .projects
                .iter()
                .any(|p| registered_path_matches(&p.path, path))
            {
                return true;
            }
        }
    }

    false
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
        let router = McpToolHandler::tool_router();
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
        let all = McpToolHandler::router_for_surface(McpSurface::Full).list_all();
        let names: Vec<String> = McpToolHandler::router_for_surface(McpSurface::Core)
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
        let router = McpToolHandler::tool_router();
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
