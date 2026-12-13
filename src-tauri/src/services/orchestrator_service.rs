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
#[path = "orchestrator_service/dispatch_attribution.rs"]
mod dispatch_attribution;
#[path = "orchestrator_service/dispatch_retry.rs"]
mod dispatch_retry;
#[path = "orchestrator_service/ui/files_panes.rs"]
mod files_panes;
#[path = "orchestrator_service/github_tools.rs"]
mod github_tools;
#[path = "orchestrator_service/session/history_tools.rs"]
mod history_tools;
#[path = "orchestrator_service/session/io_tools.rs"]
mod io_tools;
#[path = "orchestrator_service/admin/launch_profile_tools.rs"]
mod launch_profile_tools;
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

/// 解析 `launch_task` 的 `cliTool` 参数。
///
/// 准入白名单不再硬编码在这里——改查 adapter 自己声明的
/// `supports_orchestrated_launch`（`cc-cli-adapters`）。语义与此前一致：
/// 已验证编排链路的 CLI 放行，已注册但未验证的报「暂不支持」，未注册的报「未知」。
/// `none` 不是可编排的 CLI，与未注册同样拒绝。
fn parse_launch_cli_tool(
    registry: &CliToolRegistry,
    cli_tool: Option<&str>,
) -> std::result::Result<CliTool, String> {
    let raw = cli_tool.unwrap_or("claude").trim();
    let normalized = raw.to_ascii_lowercase();
    let parsed = CliTool::from_id(&normalized).filter(|tool| *tool != CliTool::None);
    let Some(tool) = parsed else {
        return Err(format!("Unknown cliTool '{}'", raw));
    };
    let orchestrated = registry
        .get(tool.as_id())
        .map(|adapter| adapter.capabilities().supports_orchestrated_launch)
        .unwrap_or(false);
    if orchestrated {
        Ok(tool)
    } else {
        Err(format!(
            "CLI tool '{}' is not supported by launch_task yet; use direct terminal launch instead",
            raw
        ))
    }
}

/// 信封里的 parentTabId：现场解析到的派发方 tab 优先，其次重派时沿用的旧值，
/// 最后是父 TaskBinding 记录的 tab。
fn choose_parent_tab_id(
    live: Option<String>,
    inherited: Option<String>,
    parent_binding_tab: Option<String>,
) -> Option<String> {
    [live, inherited, parent_binding_tab]
        .into_iter()
        .flatten()
        .map(|id| id.trim().to_string())
        .find(|id| !id.is_empty())
}

fn reconcile_parent_session_id(
    parent_binding_id: &str,
    requested_session_id: Option<&str>,
    binding_session_id: Option<&str>,
) -> std::result::Result<Option<String>, String> {
    if let (Some(requested), Some(binding)) = (requested_session_id, binding_session_id) {
        if requested != binding {
            return Err(format!(
                "parentSessionId '{}' 与父任务绑定 '{}' 的 sessionId '{}' 不一致",
                requested, parent_binding_id, binding
            ));
        }
    }

    Ok(requested_session_id
        .map(str::to_string)
        .or_else(|| binding_session_id.map(str::to_string)))
}

/// Leader children must participate in plan messaging; ordinary nested tasks
/// remain tasks. Copy plan identity only from a verified parent leader.
fn apply_dispatch_parent(request: &mut CreateTaskBindingRequest, parent: Option<&TaskBinding>) {
    let Some(parent) = parent.filter(|parent| parent.role == TaskBindingRole::Leader) else {
        return;
    };
    request.role = Some(TaskBindingRole::Worker);
    request.plan_path = parent.plan_path.clone();
    request.normalized_plan_path = parent.normalized_plan_path.clone();
}

/// 把这次启动实际用的供应商和账号写进信封。启动响应没带（原生启动）时保留请求原值。
/// 两者成对替换：解析出的供应商和请求里的不是同一家时，请求里的账号也不能留着。
fn record_resolved_provider(envelope: &mut TaskDispatchEnvelope, launched: &LaunchTaskResponse) {
    let Some(provider_id) = launched.provider_id.as_ref() else {
        return;
    };
    if envelope.provider_id.as_ref() != Some(provider_id) {
        envelope.provider_account_id = None;
    }
    envelope.provider_id = Some(provider_id.clone());
    if launched.provider_account_id.is_some() {
        envelope.provider_account_id = launched.provider_account_id.clone();
    }
}

fn dispatch_binding_metadata(envelope: &TaskDispatchEnvelope) -> serde_json::Value {
    serde_json::json!({ "dispatchEnvelope": envelope })
}

/// Dispatch metadata plus caller extras (resultSchema, workflow receipt). Without
/// extras this is exactly [`dispatch_binding_metadata`].
fn dispatch_binding_metadata_with(
    envelope: &TaskDispatchEnvelope,
    result_schema: Option<&serde_json::Value>,
    extra: Option<&serde_json::Value>,
) -> serde_json::Value {
    let mut metadata = dispatch_binding_metadata(envelope);
    if let Some(schema) = result_schema {
        metadata["resultSchema"] = schema.clone();
    }
    if let Some(serde_json::Value::Object(extra)) = extra {
        for (key, value) in extra {
            metadata[key.as_str()] = value.clone();
        }
    }
    metadata
}

fn pipe_workspace_id(workspace_name: Option<&str>, project_path: Option<&str>) -> String {
    workspace_name
        .filter(|value| !value.trim().is_empty())
        .or(project_path)
        .unwrap_or("unknown")
        .to_string()
}

#[derive(Debug, Clone)]
struct PipeEventSpec {
    correlation_id: String,
    attempt: u32,
    workspace_id: String,
    kind: PipeEventKind,
    phase: PipeEventPhase,
    from_binding: Option<String>,
    to_binding: Option<String>,
    from_session: Option<String>,
    to_session: Option<String>,
    summary: String,
    reason: Option<String>,
}

impl PipeEventSpec {
    fn new(
        correlation_id: impl Into<String>,
        workspace_id: impl Into<String>,
        kind: PipeEventKind,
        phase: PipeEventPhase,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            attempt: 0,
            workspace_id: workspace_id.into(),
            kind,
            phase,
            from_binding: None,
            to_binding: None,
            from_session: None,
            to_session: None,
            summary: String::new(),
            reason: None,
        }
    }

    fn attempt(mut self, attempt: u32) -> Self {
        self.attempt = attempt;
        self
    }

    fn bindings(mut self, from: Option<&str>, to: Option<&str>) -> Self {
        self.from_binding = from.map(str::to_string);
        self.to_binding = to.map(str::to_string);
        self
    }

    fn sessions(mut self, from: Option<&str>, to: Option<&str>) -> Self {
        self.from_session = from.map(str::to_string);
        self.to_session = to.map(str::to_string);
        self
    }

    fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    fn reason(mut self, reason: Option<&str>) -> Self {
        self.reason = reason.map(str::to_string);
        self
    }

    fn into_request(self) -> PipeEventRequest {
        PipeEventRequest {
            correlation_id: self.correlation_id,
            attempt: self.attempt,
            workspace_id: self.workspace_id,
            kind: self.kind,
            phase: self.phase,
            from_binding: self.from_binding,
            to_binding: self.to_binding,
            from_session: self.from_session,
            to_session: self.to_session,
            summary: self.summary,
            reason: self.reason,
        }
    }
}

fn emit_pipe_event(service: &PipeEventService, spec: PipeEventSpec) {
    service.emit(spec.into_request());
}

fn dispatch_task_environment(
    binding_id: Option<&str>,
    dispatch_task_id: Option<&str>,
) -> Option<HashMap<String, String>> {
    let mut env = HashMap::new();
    if let Some(binding_id) = binding_id.filter(|value| !value.trim().is_empty()) {
        env.insert(
            "CC_PANES_TASK_BINDING_ID".to_string(),
            binding_id.to_string(),
        );
    }
    if let Some(dispatch_task_id) = dispatch_task_id.filter(|value| !value.trim().is_empty()) {
        env.insert(
            "CC_PANES_DISPATCH_TASK_ID".to_string(),
            dispatch_task_id.to_string(),
        );
    }
    (!env.is_empty()).then_some(env)
}

fn dispatch_envelope_from_binding(
    binding: &TaskBinding,
) -> std::result::Result<TaskDispatchEnvelope, String> {
    let value = binding
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("dispatchEnvelope"))
        .cloned()
        .ok_or_else(|| {
            format!(
                "TaskBinding '{}' is not a dispatch_task binding",
                binding.id
            )
        })?;
    serde_json::from_value(value).map_err(|error| {
        format!(
            "TaskBinding '{}' has an invalid dispatch envelope: {}",
            binding.id, error
        )
    })
}

fn default_dispatch_binding_title(project_path: &str, cli_tool: &str) -> String {
    let project_name = std::path::Path::new(project_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(project_path);
    format!("{} ({})", project_name, cli_tool)
}

fn bounded_dispatch_error(error: &str) -> String {
    const MAX_CHARS: usize = 500;

    let normalized = error.trim();
    let clipped = normalized.chars().take(MAX_CHARS).collect::<String>();
    if normalized.chars().count() > MAX_CHARS {
        format!("{}...", clipped)
    } else {
        clipped
    }
}

fn parse_provider_selection(
    provider_selection: Option<&str>,
) -> std::result::Result<LaunchProviderSelection, String> {
    match provider_selection.unwrap_or("inherit") {
        "inherit" => Ok(LaunchProviderSelection::Inherit),
        "explicit" => Ok(LaunchProviderSelection::Explicit),
        "none" => Ok(LaunchProviderSelection::None),
        other => Err(format!("Unknown providerSelection '{}'", other)),
    }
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

        // 状态跃迁 → 状态回写 + 通知（见 `subscribe_status_notification_listener`）。
        subscribe_status_notification_listener(
            &state,
            turn_notify_registry,
            Arc::new(|timer| {
                tauri::async_runtime::spawn(timer);
            }),
        );

        // ============ worker report 补投 listener ============
        //
        // 必须注册在上面的通知 listener **之后**（SessionStateMachine 按注册顺序遍历）：
        // 补投里 send_worker_report_to_leader 会重读 get_all_status，依赖前一个 listener
        // 的 apply_hook_status 先把新状态写回 TerminalService。
        // 回调在 hook/PTY 线程同步执行：这里只做锁内 O(1) 检查 + spawn，重活在异步任务里。
        {
            let state_for_flush = ReportRuntime::from_app_state(&state);
            state.session_state_machine.subscribe(Arc::new(
                move |transition: &cc_panes_core::services::StateTransition| {
                    match pending_flush_action(transition.to) {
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
                                tauri::async_runtime::spawn(flush_pending_reports(
                                    flush_state,
                                    sid,
                                ));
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
                    }
                },
            ));
        }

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
                    // W8 门禁状态由 lib.rs manage（带设置 / 台账 / 事件）；拿不到就挂一个
                    // 永远透传的替身，路由存在但不生效，ctl 侧表现为"门禁关"。
                    let heavy_jobs =
                        state.late_services.heavy_job_gate.get().unwrap_or_else(|| {
                            warn!(
                                "[orchestrator] heavy job gate state missing; routes passthrough"
                            );
                            Arc::new(crate::services::HeavyJobGateState::new(
                                state.token.clone(),
                                Arc::new(
                                    crate::services::heavy_job_routes::DisabledHeavyJobEnvironment,
                                ),
                            ))
                        });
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

/// 长工具复查定时器的派发方式：生产是 `tauri::async_runtime::spawn`（listener 在 hook/PTY 线程
/// 同步回调，不一定在 tokio 上下文里），测试换成测试运行时的句柄以便用暂停时钟。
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

// ============ MCP Server 层 ============

// ---- Workspace MCP 参数 ----

// ---- Todo MCP 参数 ----

// ---- Memory MCP 参数 ----

// ---- Skill MCP 参数 ----

// ---- File MCP 参数 ----

// ---- PTY Control MCP 参数 ----

// ---- Launch History / Resume Sessions MCP 参数 ----

/// Serializes a query page, optionally keeping only the requested item fields
/// (issue #64-#2). Unknown names are ignored; `id` is always kept so callers can
/// follow up with get_task_status.
fn task_binding_query_json(
    result: &TaskBindingQueryResult,
    fields: Option<&[String]>,
) -> std::result::Result<String, serde_json::Error> {
    let fields: Option<Vec<&str>> = fields
        .map(|fields| {
            fields
                .iter()
                .map(|field| field.trim())
                .filter(|field| !field.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|fields| !fields.is_empty());
    let Some(fields) = fields else {
        return serde_json::to_string(result);
    };
    let mut value = serde_json::to_value(result)?;
    if let Some(items) = value
        .get_mut("items")
        .and_then(serde_json::Value::as_array_mut)
    {
        for item in items {
            if let Some(object) = item.as_object_mut() {
                object.retain(|key, _| key == "id" || fields.contains(&key.as_str()));
            }
        }
    }
    serde_json::to_string(&value)
}

fn compact_task_bindings(items: &mut [TaskBinding]) {
    for item in items {
        if let Some(prompt) = &mut item.prompt {
            let count = prompt.chars().count();
            if count > 200 {
                let head: String = prompt.chars().take(200).collect();
                *prompt = format!("{head}…（共 {count} 字）");
            }
        }
        item.metadata = None;
    }
}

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

    /// 推导 parent_session_id：当前 MCP 调用是否来自某个已知 CLI 实例。
    /// caller_launch_id 由 URL query 注入；外部 Claude Code 或 REST 直连时为
    /// None，结果落到顶层。launch_task 与 open_terminal_tab 共用。
    fn resolve_parent_session_from_caller(
        &self,
        caller_launch_id: Option<String>,
    ) -> Option<String> {
        let caller_launch_id = caller_launch_id?;
        // daemon 模式下会话建在 daemon 进程，必须走 backend 反查；失败再退回
        // launch_history DB（跨进程持久，但异步 backfill 可能尚未落库）。
        if let Some(session_id) = self
            .state
            .terminal_backend
            .backend()
            .find_session_id_by_launch_id(&caller_launch_id)
            .ok()
            .flatten()
        {
            return Some(session_id);
        }

        match self
            .state
            .launch_history_service
            .find_by_launch_id(&caller_launch_id)
        {
            Ok(Some(rec)) => rec.pty_session_id,
            Ok(None) => {
                debug!(
                    caller_launch_id = %caller_launch_id,
                    "mcp::launch: caller launch_id has no live session or history record yet"
                );
                None
            }
            Err(error) => {
                warn!(
                    caller_launch_id = %caller_launch_id,
                    err = %error,
                    "mcp::launch: failed to look up caller launch record"
                );
                None
            }
        }
    }

    /// 记录 `launching` 任务状态（get_task_status(taskId) 的数据源）并清理旧任务。
    fn record_launching_task(&self, task_id: &str, session_id: &str) {
        let mut tasks = self.state.tasks.lock().unwrap_or_else(|e| e.into_inner());
        cleanup_stale_tasks(&mut tasks);
        tasks.insert(
            task_id.to_string(),
            TaskStatus {
                task_id: task_id.to_string(),
                session_id: session_id.to_string(),
                status: "launching".to_string(),
                error: None,
                created_at: std::time::Instant::now(),
            },
        );
    }

    fn resolve_dispatch_plan(
        &self,
        launch: &McpLaunchTaskParams,
        parent_binding_id: Option<String>,
        parent_session_id: Option<String>,
    ) -> std::result::Result<TaskDispatchPlan, String> {
        let mut plan = TaskDispatchService::default().plan(TaskDispatchRequest {
            cli_tool: launch.cli_tool.clone(),
            project_path: launch.project_path.clone(),
            workspace_name: launch.workspace_name.clone(),
            profile_id: launch.profile_id.clone(),
            cwd: launch.cwd.clone(),
            permission_mode: launch.permission_mode.clone(),
            model_id: launch.model_id.clone(),
            provider_id: launch.provider_id.clone(),
            provider_account_id: launch.provider_account_id.clone(),
            provider_selection: launch.provider_selection.clone(),
            runtime_kind: launch.runtime_kind.clone(),
            prompt: launch.prompt.clone(),
            resume_id: launch.resume_id.clone(),
            fork_session_id: launch.fork_session_id.clone(),
            parent_binding_id,
            parent_session_id,
            parent_tab_id: None,
        })?;

        if !is_project_registered(&self.state, &launch.project_path) {
            return Err(format!("项目路径 '{}' 未注册", launch.project_path));
        }

        let project_context = resolve_project_launch_context(
            &launch.project_path,
            launch.workspace_name.as_deref(),
            launch.profile_id.as_deref(),
            &self.state.workspace_service,
        );
        parse_provider_selection(launch.provider_selection.as_deref())?;
        let runtime = resolve_launch_runtime(
            &launch.project_path,
            project_context.workspace_name.as_deref(),
            Some(&plan.envelope.resolved_cli_tool),
            launch.runtime_kind.as_deref(),
            // A fork runs where its source lives, so the source ID picks the runtime too.
            // Use the planner's canonical (trimmed) IDs: the history lookup is an exact
            // match, and the launch below resolves the runtime from the same values.
            plan.envelope
                .resume_id
                .as_deref()
                .or(plan.envelope.fork_session_id.as_deref()),
            &self.state,
        )?;
        if let Some(fork_session_id) = plan.envelope.fork_session_id.as_deref() {
            validate_fork_runtime(&self.state, fork_session_id, &runtime)?;
        }
        let launch_profile_id = resolve_orchestrator_launch_profile(
            &self.state.launch_profile_service,
            project_context.launch_profile_id.as_deref(),
            &plan.envelope.resolved_cli_tool,
            runtime.kind.as_str(),
            dispatch_permission_yolo_mode(launch.permission_mode.as_deref())?,
            self.state
                .settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
        )?;
        plan.envelope.workspace_name = project_context.workspace_name;
        plan.envelope.profile_id = launch_profile_id;
        plan.envelope.runtime_kind = Some(runtime.kind.as_str().to_string());
        plan.envelope.cwd = Some(resolve_runtime_launch_cwd(
            &launch.project_path,
            launch.cwd.as_deref(),
            &runtime,
        )?);

        if let Some(parent_id) = plan.envelope.parent_binding_id.clone() {
            let parent = self
                .state
                .task_binding_service
                .get(&parent_id)
                .map_err(|error| format!("查询父任务绑定失败: {}", error))?
                .ok_or_else(|| format!("父任务绑定 '{}' 不存在", parent_id))?;
            plan.envelope.parent_session_id = reconcile_parent_session_id(
                &parent_id,
                plan.envelope.parent_session_id.as_deref(),
                parent.session_id.as_deref(),
            )?;
            // Baseline only; run_durable_dispatch prefers the live caller tab.
            plan.envelope.parent_tab_id = parent.tab_id.filter(|id| !id.trim().is_empty());
        }

        Ok(plan)
    }

    fn create_dispatch_binding(
        &self,
        plan: &mut TaskDispatchPlan,
        launch: &McpLaunchTaskParams,
    ) -> std::result::Result<TaskBinding, String> {
        let title = launch
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                default_dispatch_binding_title(
                    &launch.project_path,
                    &plan.envelope.resolved_cli_tool,
                )
            });
        let parent = plan
            .envelope
            .parent_binding_id
            .as_deref()
            .map(|id| {
                self.state
                    .task_binding_service
                    .get(id)
                    .map_err(|error| format!("查询父任务绑定失败: {}", error))?
                    .ok_or_else(|| format!("父任务绑定 '{}' 不存在", id))
            })
            .transpose()?;
        let mut request = CreateTaskBindingRequest {
            title,
            role: Some(TaskBindingRole::Task),
            parent_id: plan.envelope.parent_binding_id.clone(),
            plan_path: None,
            normalized_plan_path: None,
            prompt: launch.prompt.clone(),
            session_id: None,
            resume_id: launch.resume_id.clone(),
            pane_id: launch.pane_id.clone(),
            tab_id: None,
            todo_id: None,
            project_path: launch.project_path.clone(),
            workspace_name: plan.envelope.workspace_name.clone(),
            cli_tool: Some(plan.envelope.resolved_cli_tool.clone()),
            worker_kind: None,
            metadata: None,
        };
        apply_dispatch_parent(&mut request, parent.as_ref());
        let binding = self
            .state
            .task_binding_service
            .create(request)
            .map_err(|error| format!("创建任务绑定失败: {}", error))?;

        plan.attach_binding_id(binding.id.clone());
        self.state
            .task_binding_service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    metadata: Some(dispatch_binding_metadata_with(
                        &plan.envelope,
                        launch.result_schema.as_ref(),
                        launch.binding_metadata.as_ref(),
                    )),
                    ..Default::default()
                },
            )
            .map_err(|error| format!("持久化任务派发信封失败: {}", error))
    }

    fn mark_dispatch_binding_running(
        &self,
        binding_id: &str,
        session_id: &str,
        metadata: serde_json::Value,
    ) -> std::result::Result<TaskBinding, String> {
        let existing = self
            .state
            .task_binding_service
            .get(binding_id)
            .map_err(|error| format!("查询任务派发绑定失败: {}", error))?
            .ok_or_else(|| format!("TaskBinding '{}' 不存在", binding_id))?;
        let status = dispatch_running_status(existing.status);
        self.state
            .task_binding_service
            .update(
                binding_id,
                UpdateTaskBindingRequest {
                    session_id: Some(session_id.to_string()),
                    status,
                    metadata: Some(metadata),
                    ..Default::default()
                },
            )
            .map_err(|error| format!("回填任务派发会话失败: {}", error))
    }

    /// Attach the PTY as soon as the launcher has created it.
    ///
    /// `dispatch_task` performs a second, metadata-complete update after
    /// `launch_task` returns. This earlier update closes the window in which a
    /// very short-lived worker could emit `terminal-exit` while its durable
    /// binding still had no session id.
    fn mark_dispatch_binding_started(
        &self,
        binding_id: &str,
        session_id: &str,
    ) -> std::result::Result<TaskBinding, String> {
        let existing = self
            .state
            .task_binding_service
            .get(binding_id)
            .map_err(|error| format!("查询任务派发绑定失败: {}", error))?
            .ok_or_else(|| format!("TaskBinding '{}' 不存在", binding_id))?;
        self.state
            .task_binding_service
            .update(
                binding_id,
                UpdateTaskBindingRequest {
                    session_id: Some(session_id.to_string()),
                    status: dispatch_running_status(existing.status),
                    ..Default::default()
                },
            )
            .map_err(|error| format!("提前回填任务派发会话失败: {}", error))
    }

    fn mark_dispatch_binding_failed(&self, binding_id: &str, launch_error: &str) {
        if let Err(error) = self.state.task_binding_service.update(
            binding_id,
            UpdateTaskBindingRequest {
                status: Some(TaskBindingStatus::Failed),
                completion_summary: Some(bounded_dispatch_error(launch_error)),
                ..Default::default()
            },
        ) {
            warn!(binding_id, err = %error, "mcp::dispatch_task failed to mark TaskBinding failed");
        }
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

fn dispatch_running_status(status: TaskBindingStatus) -> Option<TaskBindingStatus> {
    match status {
        // A terminal lifecycle event may have won the race with the response
        // path. Never resurrect a durable terminal outcome.
        TaskBindingStatus::Completed | TaskBindingStatus::Failed => None,
        TaskBindingStatus::Pending | TaskBindingStatus::Running | TaskBindingStatus::Waiting => {
            Some(TaskBindingStatus::Running)
        }
    }
}

impl McpToolHandler {
    /// 全部工具 = 主路由 + 各子模块路由（子模块只在这里追加一项）。
    fn tool_router() -> ToolRouter<Self> {
        Self::base_tool_router()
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
    }
}

#[tool_router(router = base_tool_router)]
impl McpToolHandler {
    /// 派任务给任意已注册 CLI：新建会话（prompt）、恢复（resumeId）或分叉（forkSessionId），总是建 TaskBinding 便于跟踪；
    /// 传 parentBindingId / parentSessionId 则成为子任务，worker 可 report_to_leader。
    #[tool]
    async fn dispatch_task(
        &self,
        Parameters(params): Parameters<McpLaunchTaskParams>,
        extensions: Extensions,
    ) -> String {
        self.run_durable_dispatch(params, extensions).await
    }

    /// 持久化派发的实现：建 TaskBinding + 派发信封，再复用 launch_task 启动。
    /// launch_task 带父信息时也走这里；进入前必须把父字段取走，否则会递归。
    async fn run_durable_dispatch(
        &self,
        mut launch: McpLaunchTaskParams,
        extensions: Extensions,
    ) -> String {
        let parent_binding_id = launch.parent_binding_id.take();
        let parent_session_id = launch.parent_session_id.take();
        if let Err(error) = workflow_tools::check_result_schema(&launch) {
            return format!("错误: {error}");
        }
        let prompt_len = launch
            .prompt
            .as_ref()
            .map(|prompt| prompt.len())
            .unwrap_or(0);
        info!(
            project = %launch.project_path,
            cli_tool = ?launch.cli_tool,
            prompt_len,
            is_resume = launch.resume_id.is_some(),
            is_fork = launch.fork_session_id.is_some(),
            "mcp::dispatch_task"
        );

        let mut plan =
            match self.resolve_dispatch_plan(&launch, parent_binding_id, parent_session_id) {
                Ok(plan) => plan,
                Err(error) => return format!("错误: {}", error),
            };
        // 归属：谁派的（终端 / Agent 对话 / Bot / workflow / 恢复 / 重试），写进信封。
        self.attribute_dispatch(
            &mut plan.envelope,
            &extensions,
            launch.dispatch_origin.take(),
            launch.inherited_parent_tab_id.take(),
            launch.inherited_attribution.take(),
        )
        .await;
        // TaskDispatchService normalizes resume IDs for the durable envelope. Keep the
        // launcher input in lockstep so the PTY receives the same canonical session ID.
        launch.resume_id = plan.envelope.resume_id.clone();
        launch.fork_session_id = plan.envelope.fork_session_id.clone();
        let binding = match self.create_dispatch_binding(&mut plan, &launch) {
            Ok(binding) => binding,
            Err(error) => return format!("错误: {}", error),
        };
        let binding_id = binding.id;
        workflow_tools::append_result_instruction(&mut launch, &binding_id);
        if plan.envelope.parent_binding_id.is_some() && plan.envelope.mcp.can_control_orchestration
        {
            if let Some(prompt) = launch.prompt.as_mut() {
                prompt.push_str(&worker_supervision::worker_etiquette(&binding_id));
            }
        }
        let has_parent = plan.envelope.parent_binding_id.is_some();
        let dispatch_correlation_id = plan.envelope.task_id.clone();
        let parent_binding_id = plan.envelope.parent_binding_id.clone();
        let parent_session_id = plan.envelope.parent_session_id.clone();
        if has_parent {
            emit_pipe_event(
                &self.state.pipe_event_service,
                PipeEventSpec::new(
                    dispatch_correlation_id.clone(),
                    pipe_workspace_id(
                        plan.envelope.workspace_name.as_deref(),
                        Some(&plan.envelope.project_path),
                    ),
                    PipeEventKind::Dispatch,
                    PipeEventPhase::Queued,
                )
                .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                .sessions(parent_session_id.as_deref(), None)
                .summary("task dispatch queued"),
            );
        }
        launch.cli_tool = Some(plan.envelope.resolved_cli_tool.clone());
        launch.dispatch_binding_id = Some(binding_id.clone());
        launch.dispatch_task_id = Some(plan.envelope.task_id.clone());

        if has_parent {
            emit_pipe_event(
                &self.state.pipe_event_service,
                PipeEventSpec::new(
                    dispatch_correlation_id.clone(),
                    pipe_workspace_id(
                        plan.envelope.workspace_name.as_deref(),
                        Some(&plan.envelope.project_path),
                    ),
                    PipeEventKind::Dispatch,
                    PipeEventPhase::Flowing,
                )
                .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                .sessions(parent_session_id.as_deref(), None)
                .summary("task dispatch flowing"),
            );
        }

        // Reuse the established launcher so session restoration, history backfill,
        // frontend placement, and launch status remain identical to launch_task.
        let extra_schema = launch.result_schema.take();
        let extra_metadata = launch.binding_metadata.take();
        let launch_output = self.launch_task(Parameters(launch), extensions).await;
        let launch_response = match serde_json::from_str::<LaunchTaskResponse>(&launch_output) {
            Ok(response) => response,
            Err(_) => {
                self.mark_dispatch_binding_failed(&binding_id, &launch_output);
                if has_parent {
                    emit_pipe_event(
                        &self.state.pipe_event_service,
                        PipeEventSpec::new(
                            dispatch_correlation_id,
                            pipe_workspace_id(
                                plan.envelope.workspace_name.as_deref(),
                                Some(&plan.envelope.project_path),
                            ),
                            PipeEventKind::Dispatch,
                            PipeEventPhase::Failed,
                        )
                        .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                        .sessions(parent_session_id.as_deref(), None)
                        .summary("task dispatch failed")
                        .reason(Some(&bounded_dispatch_error(&launch_output))),
                    );
                }
                return launch_output;
            }
        };
        if has_parent {
            emit_pipe_event(
                &self.state.pipe_event_service,
                PipeEventSpec::new(
                    dispatch_correlation_id,
                    pipe_workspace_id(
                        plan.envelope.workspace_name.as_deref(),
                        Some(&plan.envelope.project_path),
                    ),
                    PipeEventKind::Dispatch,
                    PipeEventPhase::Delivered,
                )
                .bindings(parent_binding_id.as_deref(), Some(&binding_id))
                .sessions(
                    parent_session_id.as_deref(),
                    Some(&launch_response.session_id),
                )
                .summary("task dispatch delivered"),
            );
        }

        // 信封里存解析后实际用的供应商和账号：供应商是继承来的时请求里是空的，
        // 之后默认供应商换了，重派 / 恢复仍要回到原来那家的原账号。
        record_resolved_provider(&mut plan.envelope, &launch_response);
        let persistence_warning = self
            .mark_dispatch_binding_running(
                &binding_id,
                &launch_response.session_id,
                dispatch_binding_metadata_with(
                    &plan.envelope,
                    extra_schema.as_ref(),
                    extra_metadata.as_ref(),
                ),
            )
            .err();
        if let Some(error) = persistence_warning.as_deref() {
            warn!(binding_id, err = %error, "mcp::dispatch_task session launched but TaskBinding finalization failed");
        }

        // 精简响应：完整派发信封走 get_task_status(bindingId)，这里只留调用方马上要用的字段。
        let mut response = serde_json::json!({
            "taskId": launch_response.task_id,
            "dispatchTaskId": plan.envelope.task_id,
            "bindingId": binding_id,
            "sessionId": launch_response.session_id,
            "status": launch_response.status,
            "cliTool": plan.envelope.resolved_cli_tool,
            "runtimeKind": launch_response.runtime_kind,
            "profileId": launch_response.launch_profile_id,
            "mcp": plan.envelope.mcp,
            "notice": launch_response.notice,
        });
        if let Some(error) = persistence_warning {
            response["persistenceWarning"] = serde_json::Value::String(error);
        }
        response.to_string()
    }

    /// 启动 CLI 会话（prompt）或恢复（resumeId），不建 TaskBinding；带父字段时等同 dispatch_task。
    /// 会话内请用 dispatch_task；本工具留给 ctl / UI。
    #[tool]
    async fn launch_task(
        &self,
        Parameters(mut params): Parameters<McpLaunchTaskParams>,
        extensions: Extensions,
    ) -> String {
        if params.parent_binding_id.is_some() || params.parent_session_id.is_some() {
            return self.run_durable_dispatch(params, extensions).await;
        }
        let is_resume = params.resume_id.is_some();
        let prompt_len = params.prompt.as_ref().map(|p| p.len()).unwrap_or(0);
        info!(project = %params.project_path, prompt_len, is_resume, "mcp::launch_task");

        // 从 HTTP 请求 URL 上的 `?launchId=...` 提取 caller launch_id（由 cli-adapters
        // 在写 MCP URL 时附带）。读不到时调用方可能不是 cc-pane 启动的 Claude（外部
        // claude code、REST、测试），此时父信息留空 → 顶层编号。
        let caller_launch_id = caller_launch_id_from_extensions(&extensions);

        // 参数校验：prompt 和 resumeId 互斥，必须且只能提供其一
        if params.prompt.is_some() && params.resume_id.is_some() && !params.allow_resume_with_prompt
        {
            return "错误: prompt 和 resumeId 互斥，不能同时提供".to_string();
        }
        if params.resume_id.is_some() && params.fork_session_id.is_some() {
            return "错误: resumeId 和 forkSessionId 互斥，不能同时提供".to_string();
        }
        if params.prompt.is_none() && params.resume_id.is_none() && params.fork_session_id.is_none()
        {
            return "错误: 必须提供 prompt、resumeId 或 forkSessionId 其中之一".to_string();
        }
        if let Some(fork_session_id) = params.fork_session_id.as_mut() {
            *fork_session_id = fork_session_id.trim().to_string();
            if !cc_cli_adapters::is_valid_fork_session_id(fork_session_id) {
                return "错误: forkSessionId 不是合法的会话 ID".to_string();
            }
        }
        if params
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.trim().is_empty())
        {
            return "错误: prompt 不能为空".to_string();
        }
        if params
            .resume_id
            .as_deref()
            .is_some_and(|resume_id| resume_id.trim().is_empty())
        {
            return "错误: resumeId 不能为空".to_string();
        }
        if let Some(resume_id) = params.resume_id.as_mut() {
            *resume_id = resume_id.trim().to_string();
        }

        // 白名单校验（DB 项目 + 工作空间项目）
        if !is_project_registered(&self.state, &params.project_path) {
            return format!("错误: 项目路径 '{}' 未注册", params.project_path);
        }

        let project_context = resolve_project_launch_context(
            &params.project_path,
            params.workspace_name.as_deref(),
            params.profile_id.as_deref(),
            &self.state.workspace_service,
        );
        let yolo_mode = match dispatch_permission_yolo_mode(params.permission_mode.as_deref()) {
            Ok(mode) => mode,
            Err(error) => return format!("错误: {}", error),
        };

        let provider_selection =
            match parse_provider_selection(params.provider_selection.as_deref()) {
                Ok(selection) => selection,
                Err(error) => return format!("错误: {}", error),
            };

        // resume / fork 回到源会话当时的账号（调用方没点名时）。账号已删除不在这里兜底：
        // 解析层会报 PROVIDER_ACCOUNT_NOT_FOUND，下面原样返回。
        replay_account::replay_recorded_account(
            &self.state.launch_history_service,
            params
                .resume_id
                .as_deref()
                .or(params.fork_session_id.as_deref()),
            provider_selection,
            &mut params.provider_id,
            &mut params.provider_account_id,
        );

        // 工作空间和项目绑定由共享解析器决定；Provider、模型和推理强度仍由 TerminalService 解析。
        let ws_name = project_context.workspace_name.clone();
        let ws_path = project_context.workspace_path.clone();
        debug!(workspace = ?ws_name, path = ?ws_path, profile = ?project_context.launch_profile_id, "mcp::launch_task resolved launch context");

        let task_id = uuid::Uuid::new_v4().to_string();
        // launch_id 同时用作 history.project_id（`find_by_launch_id` 的查询键）。
        // 必须在 create_session 之前生成，作为 `?launchId=` 注入子 Claude 的 MCP URL；
        // 这样子 Claude 后续调 launch_task 时我们才能反查到它，串成 #N.M.K 的级联。
        let child_launch_id = format!("orch-{}", uuid::Uuid::new_v4());
        let project_id = child_launch_id.clone();
        let project_name = std::path::Path::new(&params.project_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(params.project_path.as_str())
            .to_string();

        // 解析 CLI 工具类型
        let cli_tool = match parse_launch_cli_tool(
            self.state.local_terminal_service.cli_registry(),
            params.cli_tool.as_deref(),
        ) {
            Ok(tool) => tool,
            Err(error) => return format!("错误: {}", error),
        };
        let requested_cli_tool = params
            .cli_tool
            .as_ref()
            .map(|_| cli_tool.as_id().to_string());

        let runtime = match resolve_launch_runtime(
            &params.project_path,
            ws_name.as_deref(),
            Some(cli_tool.as_id()),
            params.runtime_kind.as_deref(),
            params
                .resume_id
                .as_deref()
                .or(params.fork_session_id.as_deref()),
            &self.state,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return format!("错误: {}", error),
        };

        let launch_cwd =
            match resolve_runtime_launch_cwd(&params.project_path, params.cwd.as_deref(), &runtime)
            {
                Ok(cwd) => cwd,
                Err(error) => return format!("错误: {}", error),
            };

        // 分叉：适配器按 forkSessionId 生成原生分叉启动（claude `--resume <id> --fork-session`、
        // codex `fork <id>`）。不设 resume_id——子会话有自己的 ID，重启时恢复的是子会话。
        if let Some(fork_session_id) = params.fork_session_id.clone() {
            if !cc_cli_adapters::supports_session_fork(cli_tool.as_id()) {
                return format!(
                    "错误: CLI '{}' 不支持分叉（目前支持 claude、codex）",
                    cli_tool.as_id()
                );
            }
            if let Err(error) = validate_fork_runtime(&self.state, &fork_session_id, &runtime) {
                return format!("错误: {}", error);
            }
            let options = params.adapter_options.get_or_insert_with(HashMap::new);
            options.insert(
                "forkSessionId".to_string(),
                serde_json::Value::String(fork_session_id),
            );
            options.insert(
                "forkCwd".to_string(),
                serde_json::Value::String(launch_cwd.clone()),
            );
        }

        // 放在分叉校验之后：超长 prompt 会落盘，校验不过就不该留下没人清理的文件。
        let prompt_delivery = prepare_launch_prompt(
            &params.project_path,
            &task_id,
            if is_resume && !params.allow_resume_with_prompt {
                None
            } else {
                params.prompt
            },
            self.state.terminal_backend.kind(),
        );

        let launch_profile_id = match resolve_orchestrator_launch_profile(
            &self.state.launch_profile_service,
            project_context.launch_profile_id.as_deref(),
            cli_tool.as_id(),
            runtime.kind.as_str(),
            yolo_mode,
            self.state
                .settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
        ) {
            Ok(profile) => profile,
            Err(error) => return format!("错误: {}", error),
        };

        // backfill 起始时刻在 create_launch_session_with_backfill_start 里、创建 PTY 之前捕获：
        // 本地 Windows / WSL Codex 不装 hook，靠 run_launch_history_backfill 启动后扫
        // ~/.codex/sessions 反查 rollout id 回填。

        // 创建 PTY 会话（resume 时传 resume_id）
        // 把 child_launch_id 传进去，TerminalService 会写入 CC_PANES_LAUNCH_ID
        // 环境变量并把它附在 ccpanes MCP URL 的 `?launchId=` 上，让子 Claude
        // 之后再调 launch_task 时能被识别为本会话的 caller。
        //
        // 出生锚点同理必须在此预分配：PTY 建在前端决定落点之前，缺锚点的会话
        // 重启后无法被自动接管，且凭证不可改写、永远补不回来。
        let birth_anchors = mint_birth_anchors();
        let mut create_request = CoreCreateSessionRequest {
            launch_id: Some(child_launch_id.clone()),
            project_path: params.project_path.clone(),
            launch_cwd: Some(launch_cwd.clone()),
            cols: 120,
            rows: 30,
            workspace_name: None,
            provider_id: params.provider_id.clone(),
            provider_account_id: params.provider_account_id.clone(),
            model_id: params.model_id.clone(),
            provider_selection,
            launch_profile_id: None,
            workspace_path: None,
            workspace_snapshot_id: None,
            // layout 由前端解析，后端此刻不可知；见 handle_launch_task 同处注释。
            origin_layout_id: None,
            origin_tab_id: Some(birth_anchors.tab_id.clone()),
            origin_terminal_pane_id: Some(birth_anchors.terminal_pane_id.clone()),
            expected_saved_session_id: None,
            launch_claude: cli_tool != CliTool::None,
            cli_tool,
            resume_id: params.resume_id.clone(),
            skip_mcp: false,
            append_system_prompt: None,
            initial_prompt: prompt_delivery.initial_prompt,
            yolo_mode,
            adapter_options: params.adapter_options.clone(),
            extra_env: dispatch_task_environment(
                params.dispatch_binding_id.as_deref(),
                params.dispatch_task_id.as_deref(),
            ),
            ssh: runtime.ssh.clone(),
            wsl: runtime.wsl.clone(),
        };
        apply_project_launch_context_to_request(&mut create_request, &project_context);
        create_request.launch_profile_id = launch_profile_id.clone();
        let ((session_id, resolved_model_id, resolved_provider), backfill_after_ts) =
            match create_launch_session_with_backfill_start(
                self.state.terminal_backend.clone(),
                Some(self.state.session_restore_service.clone()),
                self.state.session_creator.clone(),
                create_request,
                prompt_delivery.deferred_prompt,
                PASTE_READY_WAIT_TIMEOUT,
            )
            .await
            {
                Ok(created) => created,
                Err(e) => {
                    error!(err = %e, "mcp::launch_task failed to create session");
                    let runtime_notice = runtime
                        .notice
                        .as_deref()
                        .map(|notice| format!("{} ", notice))
                        .unwrap_or_default();
                    return format!("错误: 创建会话失败: {}{}", runtime_notice, e);
                }
            };

        // Persist the session association before the remaining launch-history
        // and frontend work. The final dispatch_task update below still writes
        // the complete envelope and is intentionally retained as a retry path.
        if let Some(binding_id) = params.dispatch_binding_id.as_deref() {
            if let Err(error) = self.mark_dispatch_binding_started(binding_id, &session_id) {
                warn!(
                    binding_id,
                    session_id,
                    err = %error,
                    "mcp::launch_task could not persist early dispatch binding"
                );
            }
        }

        if let Err(error) = self
            .state
            .history_watch_manager
            .on_session_created(&session_id, &params.project_path)
        {
            warn!(session_id = %session_id, err = %error, "mcp::launch_task failed to start local history watcher");
        }

        // 记录任务状态 + 清理旧任务
        self.record_launching_task(&task_id, &session_id);

        // 同步落 launch_history 行：project_id 就是 child_launch_id，pty_session_id
        // 一并写入。这样如果子 Claude 启动后立即再调 launch_task，
        // `find_by_launch_id(child_launch_id)` 能直接命中并拿到 pty_session_id，
        // 从而把孙标签认成 #N.M.K。
        // 这是后端 in-process 路径，不走 GUI 的 `historyService.add` 异步流。
        //
        // 极窄竞态（已知，不阻塞合并）：`create_session` 已经把 PTY spawn 起来；
        // 子 Claude 进程理论上可以在我们 INSERT 之前就发出第一次 launch_task。
        // 实测窗口 = "SQLite 同步 insert（亚毫秒）" vs "子进程冷启动到能发 MCP
        // 请求（秒级）"，相差两个数量级。如果未来出现"孙标签偶发降级到顶层"
        // 的现场，再考虑把 history 写入提前到 spawn 之前（需要 launch_id ↔
        // pty_session_id 的内存映射，或把 insert 移进 TerminalService 内部）。
        let provider_selection_str = params.provider_selection.as_deref();
        let wsl_distro = runtime.wsl.as_ref().and_then(|wsl| wsl.distro.as_deref());
        if let Err(error) = self.state.launch_history_service.add_with_pty_session(
            &child_launch_id,
            &project_name,
            &params.project_path,
            &session_id,
            cli_tool.as_id(),
            runtime.kind.as_str(),
            wsl_distro,
            ws_name.as_deref(),
            ws_path.as_deref(),
            Some(&launch_cwd),
            resolved_provider.provider_id.as_deref(),
            resolved_provider.account_id.as_deref(),
            resolved_model_id.as_deref(),
            provider_selection_str,
            launch_profile_id.as_deref(),
            None,
        ) {
            warn!(
                child_launch_id = %child_launch_id,
                err = %error,
                "mcp::launch_task: failed to insert launch_history; grandchild numbering may degrade"
            );
        }

        // 本地 / WSL Codex 经 orchestrator 启动时不装 hook、不会自报 resume_session_id，
        // 也不走 GUI 的 startLaunchHistoryBackfill。这里补一个后端兜底回填：扫
        // ~/.codex/sessions 反查刚生成的 rollout id 回填 + emit history-updated，让 reload
        // 能自动恢复。仅新会话（无 resume_id）需要；resume 启动本就带 id。
        spawn_codex_launch_history_backfill_if_needed(
            self.state.session_creator.as_ref(),
            self.state.launch_history_service.clone(),
            cli_tool,
            params.resume_id.as_deref(),
            runtime.kind.as_str(),
            wsl_distro,
            &child_launch_id,
            &session_id,
            &params.project_path,
            &launch_cwd,
            &backfill_after_ts,
        );

        // 通知前端
        // 推导 parent_session_id：当前 MCP 调用是否来自某个已知 Claude 实例。
        // caller_launch_id 由 URL query 注入；外部 Claude Code 或 REST 直连时为
        // None，结果落到顶层。
        let parent_session_id = self.resolve_parent_session_from_caller(caller_launch_id);

        let event = OrchestratorLaunchEvent {
            task_id: task_id.clone(),
            session_id: session_id.clone(),
            project_path: params.project_path.clone(),
            launch_cwd: Some(launch_cwd),
            project_id,
            workspace_name: ws_name,
            provider_id: resolved_provider.provider_id.clone(),
            provider_account_id: resolved_provider.account_id.clone(),
            model_id: resolved_model_id.clone(),
            provider_selection: params.provider_selection.clone(),
            launch_profile_id: launch_profile_id.clone(),
            workspace_path: ws_path,
            title: params.title.clone(),
            resume_id: params.resume_id.clone(),
            pane_id: params.pane_id.clone(),
            layout_id: params.layout_id.clone(),
            layout_name: params.layout_name.clone(),
            tab_id: Some(birth_anchors.tab_id),
            terminal_pane_id: Some(birth_anchors.terminal_pane_id),
            cli_tool: requested_cli_tool,
            runtime_kind: runtime.kind.as_str().to_string(),
            runtime_source: runtime.source.to_string(),
            notice: runtime.notice.clone(),
            wsl: runtime.wsl.clone(),
            ssh: runtime.ssh.clone(),
            placement: params.placement.clone(),
            parent_session_id,
        };
        let _ = self.state.ui.announce_launch(&event);

        serde_json::json!({
            "taskId": task_id,
            "sessionId": session_id,
            "launchId": child_launch_id,
            "status": "launching",
            "runtimeKind": runtime.kind.as_str(),
            "runtimeSource": runtime.source,
            "profileId": launch_profile_id,
            "notice": runtime.notice,
            // 实际用的供应商和账号（成对）；dispatch_task 把它们写进派发信封，重派时回到同一对。
            "providerId": resolved_provider.provider_id,
            "providerAccountId": resolved_provider.account_id
        })
        .to_string()
    }

    /// 创建 TaskBinding（编排任务记录）。
    #[tool]
    async fn create_task_binding(
        &self,
        Parameters(params): Parameters<McpCreateTaskBindingParams>,
    ) -> String {
        use crate::models::task_binding::{CreateTaskBindingRequest, TaskBindingRole};
        info!(title = %params.title, "mcp::create_task_binding");

        let req = CreateTaskBindingRequest {
            title: params.title,
            role: params.role.and_then(|s| s.parse::<TaskBindingRole>().ok()),
            parent_id: params.parent_id,
            plan_path: params.plan_path,
            normalized_plan_path: params.normalized_plan_path,
            prompt: params.prompt,
            session_id: params.session_id,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            todo_id: None,
            project_path: params.project_path,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            worker_kind: None,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.create(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 创建 TaskBinding 失败: {}", e),
        }
    }

    /// 更新编排任务的状态、进度、摘要等信息。completed 仅表示 Agent 执行结束，不代表检查通过或用户验收。
    /// 检查与人工验收状态由任务详情中的完成条件和真实检查证据决定，不能通过 status 或 metadata 设置。
    #[tool]
    async fn update_task_binding(
        &self,
        Parameters(params): Parameters<McpUpdateTaskBindingParams>,
    ) -> String {
        use crate::models::task_binding::{
            TaskBindingRole, TaskBindingStatus, UpdateTaskBindingRequest,
        };
        info!(id = %params.id, "mcp::update_task_binding");
        let task_id = params.id.clone();
        let metadata = match workflow_tools::merge_validated_result(
            &self.state.task_binding_service,
            &task_id,
            params.metadata,
            params.result,
        ) {
            Ok(metadata) => metadata,
            Err(error) => return format!("错误: {error}"),
        };

        let req = UpdateTaskBindingRequest {
            title: params.title,
            role: params.role.and_then(|s| s.parse::<TaskBindingRole>().ok()),
            parent_id: params.parent_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
            prompt: params.prompt,
            session_id: params.session_id,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            status: params
                .status
                .and_then(|s| s.parse::<TaskBindingStatus>().ok()),
            progress: params.progress,
            completion_summary: params.completion_summary,
            exit_code: params.exit_code,
            sort_order: None,
            worker_kind: None,
            metadata,
        };

        match worker_report_requests::update_binding_and_notify(
            ReportRuntime::from_app_state(&self.state),
            &task_id,
            req,
        ) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {error}")),
            Err(error) => format!("错误: 更新 TaskBinding 失败: {error}"),
        }
    }

    /// 删除指定 TaskBinding。
    #[tool]
    async fn delete_task_binding(
        &self,
        Parameters(params): Parameters<McpDeleteTaskBindingParams>,
    ) -> String {
        info!(id = %params.id, "mcp::delete_task_binding");
        match self.state.task_binding_service.delete(&params.id) {
            Ok(deleted) => serde_json::json!({
                "success": true,
                "deleted": deleted,
                "id": params.id,
            })
            .to_string(),
            Err(e) => format!("错误: 删除 TaskBinding 失败: {}", e),
        }
    }

    /// 根据终端会话 ID 查找 TaskBinding。
    #[tool]
    async fn find_task_binding_by_session(
        &self,
        Parameters(params): Parameters<McpFindTaskBindingBySessionParams>,
    ) -> String {
        debug!(session_id = %params.session_id, "mcp::find_task_binding_by_session");
        match self
            .state
            .task_binding_service
            .find_by_session_id(&params.session_id)
        {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 查询 TaskBinding 失败: {}", e),
        }
    }

    /// 兼容旧调用方：等同 get_task_status(bindingId)。
    #[tool]
    async fn get_task_dispatch(
        &self,
        Parameters(params): Parameters<McpGetTaskDispatchParams>,
    ) -> String {
        self.task_dispatch_status(&params.binding_id)
    }

    /// worker 主动向 leader 上报状态 / 摘要（自动上报没触发时用）。
    #[tool]
    async fn report_to_leader(
        &self,
        Parameters(params): Parameters<McpReportToLeaderParams>,
    ) -> String {
        info!(worker_id = %params.worker_id, "mcp::report_to_leader");
        let result =
            worker_report_requests::report(ReportRuntime::from_app_state(&self.state), params)
                .await;
        serde_json::to_string(&result).unwrap_or_else(|error| format!("错误: 序列化失败: {error}"))
    }

    /// worker 向自己的 leader 提问（代替 AskUserQuestion）。leader 能推出答案就直接用
    /// send_to_worker 回答，推不出再问用户。调用后结束本轮等回复，不要轮询。
    #[tool]
    async fn ask_leader(
        &self,
        Parameters(params): Parameters<McpAskLeaderParams>,
        extensions: Extensions,
    ) -> String {
        let reply = |value: serde_json::Value| value.to_string();
        if params.question.trim().is_empty() {
            return reply(serde_json::json!({"error":"question 不能为空"}));
        }
        let service = &self.state.task_binding_service;
        let worker = match params
            .worker_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            Some(id) => service.get(id).map_err(|e| e.to_string()),
            None => match resolve_caller_session_id(&self.state, &extensions) {
                Ok(session_id) => service
                    .find_by_session_id(&session_id)
                    .map_err(|e| e.to_string()),
                Err(error) => Err(error),
            },
        };
        let worker = match worker {
            Ok(Some(worker)) => worker,
            Ok(None) => {
                return reply(serde_json::json!({
                    "error":"找不到你的任务绑定：你不是被派出的 worker，直接问用户即可"
                }))
            }
            Err(error) => return reply(serde_json::json!({"error":error})),
        };
        info!(worker_id = %worker.id, "mcp::ask_leader");
        let Some(leader_id) = worker.parent_id.clone() else {
            return reply(serde_json::json!({
                "error":"你没有 leader（不是被派出的 worker），直接问用户即可"
            }));
        };
        let text = worker_supervision::worker_question_text(
            &worker,
            &params.question,
            &params.options,
            params.recommended.as_deref(),
        );
        match worker_supervision::notify_leader(&self.state, &leader_id, &worker, text).await {
            Ok(()) => reply(serde_json::json!({
                "sent": true,
                "next": "结束本轮等待：leader 会用 [leader-directive] 回答你。不要用 AskUserQuestion，也不要轮询。",
            })),
            Err(error) => reply(serde_json::json!({
                "error": format!("没能送到 leader（{error}），直接问用户即可"),
            })),
        }
    }

    /// leader 审批 worker 的权限请求（[worker-permission]）。allow 放行一次；deny 拒绝并把 reason 告诉 worker。
    /// 拿不准就不要回，超时后会转给用户。
    #[tool]
    async fn answer_worker_permission(
        &self,
        Parameters(params): Parameters<McpAnswerWorkerPermissionParams>,
        extensions: Extensions,
    ) -> String {
        let reply = |value: serde_json::Value| value.to_string();
        let verdict = match params.decision.trim() {
            "allow" => worker_permissions::PermissionVerdict::Allow,
            "deny" => worker_permissions::PermissionVerdict::Deny(
                params
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|reason| !reason.is_empty())
                    .unwrap_or("超出任务范围")
                    .to_string(),
            ),
            other => {
                return reply(serde_json::json!({
                    "error": format!("decision 只能是 allow 或 deny，收到 {other}")
                }))
            }
        };
        let caller =
            match resolve_caller_session_id(&self.state, &extensions).and_then(|session_id| {
                self.state
                    .task_binding_service
                    .find_by_session_id(&session_id)
                    .map_err(|e| e.to_string())
            }) {
                Ok(Some(binding)) => binding,
                Ok(None) => return reply(serde_json::json!({"error":"你不是 leader，不能审批"})),
                Err(error) => return reply(serde_json::json!({"error":error})),
            };
        info!(request_id = %params.request_id, leader_id = %caller.id, "mcp::answer_worker_permission");
        match worker_permissions::answer(params.request_id.trim(), &caller.id, verdict) {
            Ok(()) => reply(serde_json::json!({"ok": true})),
            Err(error) => reply(serde_json::json!({"error": error})),
        }
    }

    /// 原样重派一个失败的 dispatch_task 任务（同 prompt/CLI/工作区，新会话、仍挂在原 leader 下）。
    /// 同一任务失败满 3 次即熔断、拒绝重派：那时应把情况交给用户决定。
    #[tool]
    async fn retry_task(&self, Parameters(params): Parameters<McpRetryTaskParams>) -> String {
        let binding_id = params.binding_id.trim();
        info!(binding_id, "mcp::retry_task");
        let reply = |value: serde_json::Value| value.to_string();
        let original = match self.state.task_binding_service.get(binding_id) {
            Ok(Some(binding)) => binding,
            Ok(None) => return reply(serde_json::json!({"error":"task binding not found"})),
            Err(error) => return reply(serde_json::json!({"error":error.to_string()})),
        };
        let attempts =
            worker_supervision::task_attempts(&self.state.task_binding_service, &original);
        if attempts >= worker_supervision::MAX_TASK_ATTEMPTS {
            return reply(serde_json::json!({
                "error": format!(
                    "已熔断：同一任务已失败 {attempts} 次，不再重派。把情况和你的判断告诉用户，由用户决定。"
                ),
                "attempts": attempts,
            }));
        }
        let _claim = match self.state.retry_gate.enter(binding_id) {
            Ok(claim) => claim,
            Err(error) => return reply(serde_json::json!({"error":error})),
        };
        match self.retry_binding(binding_id).await {
            Ok(next) => reply(serde_json::json!({
                "bindingId": next.id,
                "sessionId": next.session_id,
                "attempt": attempts + 1,
                "maxAttempts": worker_supervision::MAX_TASK_ATTEMPTS,
                "next": "结束本轮即可：完成、失败或卡住都会自动通知你，不要轮询。",
            })),
            Err(error) => reply(serde_json::json!({"error":error})),
        }
    }

    /// leader 给一个或全部 worker 下发独立指令；worker 忙时按接收顺序排队补投。
    #[tool]
    async fn send_to_worker(
        &self,
        Parameters(params): Parameters<McpSendToWorkerParams>,
        extensions: Extensions,
    ) -> String {
        info!(
            worker_session_id = params.worker_session_id.as_deref().unwrap_or(""),
            plan_id = params.plan_id.as_deref().unwrap_or(""),
            message_len = params.message.len(),
            "mcp::send_to_worker"
        );
        let mut result = SendToWorkerResult::default();
        if params.message.trim().is_empty() {
            result.error = Some("message 不能为空".to_string());
            return serde_json::to_string(&result).unwrap_or_default();
        }

        let caller_session_id = match resolve_caller_session_id(&self.state, &extensions) {
            Ok(session_id) => session_id,
            Err(error) => {
                result.error = Some(error);
                return serde_json::to_string(&result).unwrap_or_default();
            }
        };
        let (leader, targets) = match resolve_directive_targets(
            &self.state.task_binding_service,
            &caller_session_id,
            params.worker_session_id.as_deref(),
            params.plan_id.as_deref(),
        ) {
            Ok(targets) => targets,
            Err(error) => {
                result.error = Some(error);
                return serde_json::to_string(&result).unwrap_or_default();
            }
        };

        let runtime = DirectiveRuntime::from_app_state(&self.state);
        let submit = params.submit.unwrap_or(true);
        for target in targets {
            let Some(session_id) = target.session_id.clone() else {
                result.failed.push(DirectiveFailure {
                    worker_session_id: None,
                    worker_binding_id: target.worker_binding_id,
                    reason: "worker TaskBinding 缺少 sessionId".to_string(),
                });
                continue;
            };
            let directive_id = uuid::Uuid::new_v4().to_string();
            let message = externalize_long_prompt(
                &target.project_path,
                &directive_id,
                params.message.clone(),
            );
            let directive = PendingDirective {
                id: directive_id,
                kind: DirectiveKind::LeaderDirective,
                leader_binding_id: leader.id.clone(),
                worker_binding_id: target.worker_binding_id.clone(),
                worker_session_id: session_id.clone(),
                workspace_id: pipe_workspace_id(
                    leader.workspace_name.as_deref(),
                    Some(&target.project_path),
                ),
                message,
                submit,
                attempt: 0,
                queued_at: std::time::Instant::now(),
                tab_route: None,
            };
            match dispatch_directive(runtime.clone(), directive, DirectiveDeliverySource::Initial)
                .await
            {
                DirectiveAttempt::Delivered => result.delivered.push(session_id),
                DirectiveAttempt::Queued => result.queued.push(session_id),
                DirectiveAttempt::Failed(reason) => result.failed.push(DirectiveFailure {
                    worker_session_id: Some(session_id),
                    worker_binding_id: target.worker_binding_id,
                    reason,
                }),
            }
        }

        serde_json::to_string(&result)
            .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error))
    }

    /// 查询编排任务列表（按状态、项目路径过滤）；fields 投影 / compact 截断 prompt 控制返回体积
    #[tool]
    async fn query_task_bindings(
        &self,
        Parameters(params): Parameters<McpQueryTaskBindingsParams>,
    ) -> String {
        use crate::models::task_binding::{TaskBindingQuery, TaskBindingRole, TaskBindingStatus};
        debug!("mcp::query_task_bindings");

        let query = TaskBindingQuery {
            status: params
                .status
                .and_then(|s| s.parse::<TaskBindingStatus>().ok()),
            role: params.role.and_then(|s| s.parse::<TaskBindingRole>().ok()),
            parent_id: params.parent_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
            pane_id: params.pane_id,
            session_id: params.session_id,
            resume_id: params.resume_id,
            project_path: params.project_path,
            workspace_name: params.workspace_name,
            search: params.search,
            limit: params.limit,
            offset: None,
        };

        match self.state.task_binding_service.query(query) {
            Ok(mut result) => {
                // 紧凑模式（issue #64-#2）：prompt 截断为前 200 字、丢弃 metadata，
                // 避免默认返回体超出 MCP 工具上限被截断落盘。
                if params.compact.unwrap_or(false) {
                    compact_task_bindings(&mut result.items);
                }
                task_binding_query_json(&result, params.fields.as_deref())
                    .unwrap_or_else(|error| format!("错误: 序列化失败: {error}"))
            }
            Err(e) => format!("错误: 查询 TaskBindings 失败: {}", e),
        }
    }

    /// 登记 plan 协作的 leader（发起规划的会话）。
    #[tool]
    async fn register_plan_leader(
        &self,
        Parameters(params): Parameters<McpRegisterPlanLeaderParams>,
    ) -> String {
        use crate::models::task_binding::RegisterPlanLeaderRequest;
        info!(plan_path = %params.plan_path, "mcp::register_plan_leader");

        // dsh leader：MCP 调用不携带 dsh 会话身份（mcp-client 是实例级的），
        // 但 agent 只有在跑轮次时才可能调工具——此刻 `running: true` 的会话
        // 就是调用者。识别出来后以 `dsh:<workspaceKey>:<sessionId>` 存进
        // leader 的 session_id（前缀避免与 PTY id 域冲突），投递侧按前缀分流。
        let session_id = if params.leader_kind.as_deref() == Some("dsh") {
            match resolve_dsh_leader_session(&self.state.dsh_service).await {
                Ok(id) => id,
                Err(e) => return format!("错误: 识别 dsh leader 会话失败: {}", e),
            }
        } else {
            params.session_id
        };

        let req = RegisterPlanLeaderRequest {
            plan_path: params.plan_path,
            project_path: params.project_path,
            title: params.title,
            prompt: params.prompt,
            session_id: Some(session_id),
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.register_plan_leader(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 登记 Plan leader 失败: {}", e),
        }
    }

    /// 登记 plan 协作的 worker（被派发执行的会话）。
    #[tool]
    async fn register_plan_worker(
        &self,
        Parameters(params): Parameters<McpRegisterPlanWorkerParams>,
    ) -> String {
        use crate::models::task_binding::RegisterPlanWorkerRequest;
        info!(session_id = %params.session_id, "mcp::register_plan_worker");

        let req = RegisterPlanWorkerRequest {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            session_id: params.session_id,
            project_path: params.project_path,
            title: params.title,
            prompt: params.prompt,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            worker_kind: params.worker_kind,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.register_plan_worker(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 登记 Plan worker 失败: {}", e),
        }
    }

    /// 兼容旧称：登记 Plan-to-Codex 的 worker。新流程请使用 register_plan_worker。
    #[tool]
    async fn register_plan_child(
        &self,
        Parameters(params): Parameters<McpRegisterPlanWorkerParams>,
    ) -> String {
        use crate::models::task_binding::RegisterPlanChildRequest;
        info!(session_id = %params.session_id, "mcp::register_plan_child");

        let req = RegisterPlanChildRequest {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            session_id: params.session_id,
            project_path: params.project_path,
            title: params.title,
            prompt: params.prompt,
            resume_id: params.resume_id,
            pane_id: params.pane_id,
            tab_id: params.tab_id,
            workspace_name: params.workspace_name,
            cli_tool: params.cli_tool,
            worker_kind: params.worker_kind,
            metadata: params.metadata,
        };

        match self.state.task_binding_service.register_plan_child(req) {
            Ok(binding) => serde_json::to_string(&binding)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 登记 Plan worker 失败: {}", e),
        }
    }

    /// 查询一个 Plan 的 leader/worker 协作关系。默认 compact，不返回 prompt/metadata。
    #[tool]
    async fn get_plan_collaboration(
        &self,
        Parameters(params): Parameters<McpPlanCollaborationParams>,
    ) -> String {
        use crate::models::task_binding::PlanCollaborationKey;
        debug!("mcp::get_plan_collaboration");

        let key = PlanCollaborationKey {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
        };

        match self
            .state
            .task_binding_service
            .get_plan_collaboration(key, params.verbose.unwrap_or(false))
        {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 查询 Plan 协作关系失败: {}", e),
        }
    }

    /// 对一个 Plan 的 leader/worker 协作关系做活跃状态校准。
    #[tool]
    async fn reconcile_plan_collaboration(
        &self,
        Parameters(params): Parameters<McpPlanCollaborationParams>,
    ) -> String {
        use crate::models::task_binding::PlanCollaborationKey;
        debug!("mcp::reconcile_plan_collaboration");

        let key = PlanCollaborationKey {
            leader_id: params.leader_id,
            plan_path: params.plan_path,
            normalized_plan_path: None,
        };
        let live_sessions = collect_plan_live_sessions(&self.state).await;

        match self
            .state
            .task_binding_service
            .reconcile_plan_collaboration(key, live_sessions, params.verbose.unwrap_or(false))
        {
            Ok(result) => serde_json::to_string(&result)
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 校准 Plan 协作关系失败: {}", e),
        }
    }

    /// 最近的 plan 标签（不计召回热度）。
    #[tool]
    async fn list_recent_plans(
        &self,
        Parameters(params): Parameters<McpListRecentPlansParams>,
    ) -> String {
        let limit = params.limit.unwrap_or(1).clamp(1, 20);
        match self
            .state
            .plan_archive_service
            .list_recent_for_session_start(
                params.workspace_name.as_deref(),
                &params.project_path,
                limit,
            ) {
            Ok(items) => serde_json::to_string(&serde_json::json!({ "plans": items }))
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 查询最近 plan 失败: {}", e),
        }
    }

    /// 按关键词检索 plan 标签（"上次 / 之前做过"类召回），命中计热度。
    #[tool]
    async fn search_plans(&self, Parameters(params): Parameters<McpSearchPlansParams>) -> String {
        let limit = params.limit.unwrap_or(3).clamp(1, 20);
        match self.state.plan_archive_service.search_for_recall(
            &params.session_id,
            params.workspace_name.as_deref(),
            &params.project_path,
            &params.keyword,
            limit,
        ) {
            Ok(items) => serde_json::to_string(&serde_json::json!({ "plans": items }))
                .unwrap_or_else(|e| format!("错误: 序列化失败: {}", e)),
            Err(e) => format!("错误: 搜索 plan 失败: {}", e),
        }
    }

    /// 归档（淘汰）或恢复一条 plan。归档后召回与列表都不再返回该 plan。
    #[tool]
    async fn set_plan_archived(
        &self,
        Parameters(params): Parameters<McpSetPlanArchivedParams>,
    ) -> String {
        match self
            .state
            .plan_archive_service
            .set_archived(params.id, params.archived)
        {
            Ok(()) => serde_json::json!({ "success": true }).to_string(),
            Err(e) => format!("错误: 更新 plan archived 失败: {}", e),
        }
    }
}

async fn collect_plan_live_sessions(
    state: &AppState,
) -> Vec<crate::models::task_binding::PlanLiveSession> {
    let mut live_sessions = match backend_call(state, |backend| backend.get_all_status()).await {
        Ok(statuses) => statuses
            .into_iter()
            .map(|status| {
                (
                    status.session_id.clone(),
                    crate::models::task_binding::PlanLiveSession {
                        session_id: status.session_id,
                        pane_id: None,
                        tab_id: None,
                    },
                )
            })
            .collect::<HashMap<_, _>>(),
        Err(error) => {
            warn!(err = %error, "Failed to collect live terminal sessions for plan reconcile");
            HashMap::new()
        }
    };

    if let Some(panes) = query_frontend_panes(state.ui.as_ref()).await {
        apply_pane_locations(&mut live_sessions, &panes);
    }

    live_sessions.into_values().collect()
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

// ============ 辅助函数 ============

/// 长 prompt 阈值（字节）。超过此长度的 prompt 将被写入文件，用短引用替代。
/// 8KB 足以避免 Windows 命令行长度限制和 ConPTY/ink 处理异常。
const PROMPT_FILE_THRESHOLD: usize = 8192;
const PASTE_READY_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const PASTE_READY_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
const CREATE_LAUNCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(50);

struct LaunchPromptDelivery {
    initial_prompt: Option<String>,
    deferred_prompt: Option<String>,
}

fn prepare_launch_prompt(
    project_path: &str,
    task_id: &str,
    prompt: Option<String>,
    backend_kind: TerminalBackendKind,
) -> LaunchPromptDelivery {
    let Some(prompt) = prompt else {
        return LaunchPromptDelivery {
            initial_prompt: None,
            deferred_prompt: None,
        };
    };

    let can_defer = backend_kind == TerminalBackendKind::InProcess
        && prompt.len() <= PROMPT_FILE_THRESHOLD
        && prompt.contains('\n');
    if can_defer {
        return LaunchPromptDelivery {
            initial_prompt: None,
            deferred_prompt: Some(prompt),
        };
    }

    // In daemon mode the PTY reader and paste_ready flag live in the daemon process,
    // while launch_task runs in Tauri. Until the flag is bridged, preserve the positional
    // prompt path instead of waiting ten seconds on an unreadable readiness signal.
    LaunchPromptDelivery {
        initial_prompt: Some(externalize_long_prompt(project_path, task_id, prompt)),
        deferred_prompt: None,
    }
}

/// 将长 prompt 写入 `.ccpanes/.cache/prompts/<id>.md`（docs/98），返回文件路径
fn write_prompt_file(project_path: &str, id: &str, prompt: &str) -> std::io::Result<PathBuf> {
    let dir = cc_panes_core::utils::project_dirs::ensure_cache_subdir(
        std::path::Path::new(project_path),
        "prompts",
    )?;
    let file_path = dir.join(format!("{}.md", id));
    std::fs::write(&file_path, prompt)?;
    Ok(file_path)
}

/// 如果 prompt 超过阈值，写入文件并返回短引用指令；否则原样返回。
/// 这是防止长 prompt 导致终端黑屏的安全网。
fn externalize_long_prompt(project_path: &str, id: &str, prompt: String) -> String {
    if prompt.len() <= PROMPT_FILE_THRESHOLD {
        return prompt;
    }
    match write_prompt_file(project_path, id, &prompt) {
        Ok(path) => {
            info!(
                path = %path.display(),
                len = prompt.len(),
                "Long prompt externalized to file"
            );
            format!(
                "Read the detailed task description from '{}' and execute it. \
                 After reading, delete the file.",
                path.display()
            )
        }
        Err(e) => {
            warn!(err = %e, "Failed to write prompt file, using original");
            prompt
        }
    }
}

async fn wait_for_paste_ready(
    terminal_backend: Arc<TerminalBackendState>,
    session_id: &str,
    timeout: std::time::Duration,
) -> std::result::Result<bool, String> {
    let started_at = std::time::Instant::now();
    loop {
        let sid = session_id.to_string();
        let ready = backend_call_for_state(terminal_backend.clone(), move |backend| {
            backend.is_paste_ready(&sid)
        })
        .await?;
        if ready {
            return Ok(true);
        }

        let elapsed = started_at.elapsed();
        if elapsed >= timeout {
            return Ok(false);
        }
        tokio::time::sleep(std::cmp::min(
            PASTE_READY_POLL_INTERVAL,
            timeout.saturating_sub(elapsed),
        ))
        .await;
    }
}

async fn create_launch_session(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    mut request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<(String, Option<String>, ResolvedLaunchProvider), String> {
    let (session_id, _, _, resolved_model_id, resolved_provider) =
        create_backend_session_with_deadline(
            terminal_backend.clone(),
            session_restore_service.clone(),
            session_creator.clone(),
            request.clone(),
        )
        .await?;

    let Some(prompt) = deferred_prompt else {
        return Ok((session_id, resolved_model_id, resolved_provider));
    };

    if wait_for_paste_ready(terminal_backend.clone(), &session_id, ready_timeout).await? {
        submit_text_to_session(terminal_backend.backend(), &session_id, &prompt)
            .await
            .map_err(|error| error.to_string())?;
        return Ok((session_id, resolved_model_id, resolved_provider));
    }

    warn!(
        session_id = %session_id,
        timeout_ms = ready_timeout.as_millis() as u64,
        "paste readiness timed out; restarting launch with positional prompt"
    );
    let stale_session_id = session_id.clone();
    backend_call_for_state(terminal_backend.clone(), move |backend| {
        backend.kill(&stale_session_id)
    })
    .await?;

    request.initial_prompt = Some(prompt);
    let (session_id, _, _, resolved_model_id, resolved_provider) =
        create_backend_session_with_deadline(
            terminal_backend,
            session_restore_service,
            session_creator,
            request,
        )
        .await?;
    Ok((session_id, resolved_model_id, resolved_provider))
}

/// 一次启动实际用的供应商和账号。两者是一对：账号 id 只在它所属的供应商里有意义
/// （各家都有个叫 `default` 的密钥账号），落库 / 恢复 / 重派都必须成对带着。
/// 后端没报（旧 daemon、原生启动）时各自退回请求里点名的值。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ResolvedLaunchProvider {
    provider_id: Option<String>,
    account_id: Option<String>,
}

/// 所有 orchestrator 侧的会话创建都汇到这里（launch_task 两次创建路径 + runner），
/// 因此出生凭证落库也放在这一层的成功出口——上层任何新增调用点自动获得凭证。
async fn create_backend_session_with_deadline(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
) -> std::result::Result<
    (
        String,
        Arc<dyn TerminalBackend>,
        bool,
        Option<String>,
        ResolvedLaunchProvider,
    ),
    String,
> {
    let launch_id = request.launch_id.clone();
    let mut observation_request = request.clone();
    let recover_state = terminal_backend.clone();
    let mut create_task = tokio::task::spawn_blocking(move || {
        session_creator
            .create_session(&recover_state, request)
            .map(|created| {
                (
                    created.session_id,
                    created.backend,
                    created.reused_existing,
                    created.resolved_model_id,
                    ResolvedLaunchProvider {
                        provider_id: created.resolved_provider_id,
                        account_id: created.resolved_account_id,
                    },
                )
            })
            .map_err(|error| error.to_string())
    });

    match tokio::time::timeout(CREATE_LAUNCH_DEADLINE, &mut create_task).await {
        Ok(result) => {
            let (session_id, backend, reused_existing, resolved_model_id, resolved) =
                result.map_err(|error| error.to_string())??;
            // 会话恢复记「实际用的供应商和账号」这一对；后端没报（旧 daemon、原生启动）
            // 才退回请求里点名的。供应商可能是继承来的（运行配置 / 工作空间 / 默认值），
            // 之后换掉了也要回到原来那家。
            let resolved_provider = ResolvedLaunchProvider {
                provider_id: resolved
                    .provider_id
                    .or_else(|| observation_request.provider_id.clone()),
                account_id: resolved
                    .account_id
                    .or_else(|| observation_request.provider_account_id.clone()),
            };
            observation_request.provider_id = resolved_provider.provider_id.clone();
            observation_request.provider_account_id = resolved_provider.account_id.clone();
            // 出生凭证必须在 session id 返回给调用方之前落进 SQLite（与 Tauri 命令 /
            // REST 两条路径同款 fail-closed 语义）。缺凭证的会话在 app 重启后被
            // identity-mismatch 永久拦下，无法自动接管。
            if let Some(restore_service) = session_restore_service {
                let persist_backend = backend.clone();
                let persist_session_id = session_id.clone();
                tokio::task::spawn_blocking(move || {
                    cc_panes_core::services::persist_created_session_or_cleanup(
                        persist_backend.as_ref(),
                        restore_service.as_ref(),
                        &observation_request,
                        &persist_session_id,
                        reused_existing,
                    )
                })
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            }
            Ok((
                session_id,
                backend,
                reused_existing,
                resolved_model_id,
                resolved_provider,
            ))
        }
        Err(_) => {
            if let Some(launch_id) = launch_id {
                let cancel_backend = terminal_backend.backend();
                tokio::spawn(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        cancel_backend.cancel_launch(&launch_id)
                    })
                    .await;
                });
            }
            tokio::spawn(async move {
                if let Ok(Ok((session_id, backend, reused_existing, ..))) = create_task.await {
                    let _ = tokio::task::spawn_blocking(move || {
                        if reused_existing {
                            backend.release_session(&session_id)
                        } else {
                            backend.kill_with_reason(&session_id, KillReason::LaunchTimeout)
                        }
                    })
                    .await;
                }
            });
            Err(format!(
                "[LAUNCH_TIMEOUT] Terminal launch exceeded {}ms",
                CREATE_LAUNCH_DEADLINE.as_millis()
            ))
        }
    }
}

/// 智能提交：写入文本 → 延迟 → 发 Enter，确保 ink-text-input 正确识别提交
/// 参考: https://github.com/anthropics/claude-code/issues/15553
///
/// 直接复用 TerminalService::submit_text_to_session——它持有 per-session 输入锁
/// 覆盖 "写文本 + sleep + 写 Enter" 的完整序列（fix C2）。此前 orchestrator 自己
/// 拆成两次独立 write，未持锁，多个 worker 同时向同一 leader 报告时文本会交错，
/// 提交给 leader PTY 的是拼接乱码。整段放进 spawn_blocking（含内部 sleep）避免
/// 阻塞 tokio worker。
async fn submit_text_to_session(
    backend: Arc<dyn TerminalBackend>,
    session_id: &str,
    text: &str,
) -> std::result::Result<(), anyhow::Error> {
    let sid = session_id.to_string();
    let txt = text.to_string();
    tokio::task::spawn_blocking(move || backend.submit_text_to_session(&sid, &txt))
        .await?
        .map_err(|e| anyhow::anyhow!(e.to_string()))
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

    #[test]
    fn launch_prompt_selection_defers_only_in_process_multiline_text() {
        let multiline = prepare_launch_prompt(
            "/tmp/project",
            "task",
            Some("first\nsecond".to_string()),
            TerminalBackendKind::InProcess,
        );
        assert_eq!(multiline.initial_prompt, None);
        assert_eq!(multiline.deferred_prompt.as_deref(), Some("first\nsecond"));

        let single_line = prepare_launch_prompt(
            "/tmp/project",
            "task",
            Some("single line".to_string()),
            TerminalBackendKind::InProcess,
        );
        assert_eq!(single_line.initial_prompt.as_deref(), Some("single line"));
        assert_eq!(single_line.deferred_prompt, None);

        let daemon = prepare_launch_prompt(
            "/tmp/project",
            "task",
            Some("first\nsecond".to_string()),
            TerminalBackendKind::Daemon,
        );
        assert_eq!(daemon.initial_prompt.as_deref(), Some("first\nsecond"));
        assert_eq!(daemon.deferred_prompt, None);
    }

    #[test]
    fn launch_prompt_selection_keeps_long_prompt_externalization() {
        let project = tempfile::tempdir().expect("create project dir");
        let prompt = format!("first line\n{}", "x".repeat(PROMPT_FILE_THRESHOLD));

        let delivery = prepare_launch_prompt(
            project.path().to_str().expect("project path"),
            "long-task",
            Some(prompt.clone()),
            TerminalBackendKind::InProcess,
        );

        assert_eq!(delivery.deferred_prompt, None);
        assert!(delivery
            .initial_prompt
            .as_deref()
            .is_some_and(|text| text.starts_with("Read the detailed task description")));
        let prompt_file = project
            .path()
            .join(".ccpanes")
            .join(".cache")
            .join("prompts")
            .join("long-task.md");
        assert_eq!(std::fs::read_to_string(prompt_file).unwrap(), prompt);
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
    fn task_binding_query_fields_projection_keeps_only_requested_fields_and_id() {
        let mut item = test_pending_report_worker("projected");
        item.prompt = Some("x".repeat(5000));
        item.metadata = Some(serde_json::json!({ "large": "payload" }));
        let result = TaskBindingQueryResult {
            items: vec![item],
            total: 1,
            has_more: false,
            revision: Some("rev".to_string()),
        };
        let fields = vec![
            "title".to_string(),
            "status".to_string(),
            " updatedAt ".to_string(),
            "noSuchField".to_string(),
        ];

        let projected: serde_json::Value =
            serde_json::from_str(&task_binding_query_json(&result, Some(&fields)).unwrap())
                .unwrap();
        let object = projected["items"][0].as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["id", "status", "title", "updatedAt"]);
        assert_eq!(projected["total"], 1);
        assert_eq!(projected["hasMore"], false);
        assert_eq!(projected["revision"], "rev");

        // No / empty projection keeps the full legacy shape.
        for fields in [None, Some(&[][..]), Some(&[" ".to_string()][..])] {
            let full: serde_json::Value =
                serde_json::from_str(&task_binding_query_json(&result, fields).unwrap()).unwrap();
            assert!(full["items"][0]["prompt"].as_str().unwrap().len() == 5000);
            assert!(full["items"][0]["metadata"].is_object());
        }
    }

    #[test]
    fn compact_task_bindings_truncates_unicode_prompts_and_drops_metadata() {
        let mut short = test_pending_report_worker("short");
        short.prompt = Some("简短提示".to_string());
        short.metadata = Some(serde_json::json!({ "large": "payload" }));
        let mut long = test_pending_report_worker("long");
        long.prompt = Some("界".repeat(205));
        long.metadata = Some(serde_json::json!({ "large": "payload" }));
        let mut items = vec![short, long];

        compact_task_bindings(&mut items);

        assert_eq!(items[0].prompt.as_deref(), Some("简短提示"));
        assert_eq!(
            items[1]
                .prompt
                .as_ref()
                .unwrap()
                .chars()
                .take(200)
                .collect::<String>(),
            "界".repeat(200)
        );
        assert!(items[1]
            .prompt
            .as_ref()
            .unwrap()
            .ends_with("…（共 205 字）"));
        assert!(items.iter().all(|item| item.metadata.is_none()));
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
    fn test_parse_launch_cli_tool_supported_values() {
        let registry = CliToolRegistry::with_builtin_adapters();
        assert_eq!(
            parse_launch_cli_tool(&registry, None).unwrap(),
            CliTool::Claude
        );
        for (id, expected) in [
            ("codex", CliTool::Codex),
            ("opencode", CliTool::Opencode),
            ("grok", CliTool::Grok),
            ("pi", CliTool::Pi),
            ("cursor", CliTool::Cursor),
        ] {
            assert_eq!(
                parse_launch_cli_tool(&registry, Some(id)).unwrap(),
                expected
            );
        }
        assert_eq!(
            parse_launch_cli_tool(&registry, Some("  CoDeX ")).unwrap(),
            CliTool::Codex
        );
        assert_eq!(
            parse_launch_cli_tool(&registry, Some("  CuRsOr ")).unwrap(),
            CliTool::Cursor
        );
    }

    #[test]
    fn test_parse_launch_cli_tool_rejects_non_orchestrated_tools() {
        let registry = CliToolRegistry::with_builtin_adapters();
        let kimi = parse_launch_cli_tool(&registry, Some("kimi")).unwrap_err();
        assert!(kimi.contains("not supported by launch_task yet"));
        // opencode / cursor 现已放行，不应再被拒绝
        assert!(parse_launch_cli_tool(&registry, Some("opencode")).is_ok());
        assert!(parse_launch_cli_tool(&registry, Some("cursor")).is_ok());
    }

    /// `none` 与未注册 id 都必须报「未知」，不能因为 `from_id("none")` 能解析
    /// 就被当成一个可编排的 CLI 放进来。
    #[test]
    fn test_parse_launch_cli_tool_rejects_none_and_unknown() {
        let registry = CliToolRegistry::with_builtin_adapters();
        assert!(parse_launch_cli_tool(&registry, Some("none"))
            .unwrap_err()
            .contains("Unknown cliTool"));
        assert!(
            parse_launch_cli_tool(&registry, Some("definitely-not-a-cli"))
                .unwrap_err()
                .contains("Unknown cliTool")
        );
    }

    /// 准入白名单从硬编码换成 registry 能力位后，仍未验证编排链路的 CLI 必须
    /// **逐个**保持被拒。cursor 已在 0.12.x 放行，不再列入。
    #[test]
    fn test_parse_launch_cli_tool_keeps_remaining_legacy_rejections() {
        let registry = CliToolRegistry::with_builtin_adapters();
        for tool in ["kimi", "gemini", "omp", "jcode", "antigravity"] {
            let error = parse_launch_cli_tool(&registry, Some(tool))
                .expect_err(&format!("{tool} must stay rejected"));
            assert!(
                error.contains("not supported by launch_task yet"),
                "{tool}: unexpected error {error}"
            );
        }
    }

    /// registry 是生产契约（`with_builtin_adapters` 全量注册）。但准入判定现在
    /// 依赖它，所以要钉死残缺 registry 的方向：**fail-closed，一律拒绝**，
    /// 绝不能因为查不到 adapter 就放行。
    #[test]
    fn test_parse_launch_cli_tool_is_fail_closed_on_empty_registry() {
        let registry = CliToolRegistry::new();
        for tool in [None, Some("claude"), Some("codex")] {
            assert!(
                parse_launch_cli_tool(&registry, tool).is_err(),
                "empty registry must reject {tool:?}"
            );
        }
    }

    #[test]
    fn parent_tab_id_prefers_live_caller_tab_then_inherited_then_parent_binding() {
        let some = |value: &str| Some(value.to_string());
        assert_eq!(
            choose_parent_tab_id(some("tab-live"), some("tab-old"), some("tab-binding")),
            some("tab-live")
        );
        assert_eq!(
            choose_parent_tab_id(None, some("tab-old"), some("tab-binding")),
            some("tab-old")
        );
        assert_eq!(
            choose_parent_tab_id(some("  "), None, some("tab-binding")),
            some("tab-binding")
        );
        assert_eq!(choose_parent_tab_id(None, None, None), None);
    }

    #[test]
    fn parent_session_id_must_match_the_parent_binding_when_both_are_known() {
        assert_eq!(
            reconcile_parent_session_id("parent-a", None, Some("session-a")).unwrap(),
            Some("session-a".to_string())
        );
        assert_eq!(
            reconcile_parent_session_id("parent-a", Some("session-a"), Some("session-a")).unwrap(),
            Some("session-a".to_string())
        );

        let error = reconcile_parent_session_id(
            "parent-a",
            Some("session-requested"),
            Some("session-bound"),
        )
        .unwrap_err();
        assert!(error.contains("不一致"));
    }

    #[test]
    fn dispatched_leader_child_can_receive_directives_and_ordinary_tasks_stay_tasks() {
        let service = directive_test_service();
        let (leader, _) = register_directive_plan(&service, &[]);
        let mut request = CreateTaskBindingRequest {
            title: "dispatched worker".into(),
            role: Some(TaskBindingRole::Task),
            parent_id: Some(leader.id.clone()),
            plan_path: None,
            normalized_plan_path: None,
            prompt: Some("task".into()),
            session_id: Some("new-worker-session".into()),
            resume_id: None,
            pane_id: None,
            tab_id: None,
            todo_id: None,
            project_path: "D:/repo".into(),
            workspace_name: None,
            cli_tool: Some("codex".into()),
            worker_kind: None,
            metadata: None,
        };
        apply_dispatch_parent(&mut request, Some(&leader));
        let worker = service.create(request.clone()).unwrap();
        assert_eq!(worker.role, TaskBindingRole::Worker);
        assert_eq!(worker.plan_path, leader.plan_path);
        let (_, targets) =
            resolve_directive_targets(&service, "leader-session", Some("new-worker-session"), None)
                .expect("dispatch worker must be addressable by its leader");
        assert_eq!(targets[0].worker_binding_id, worker.id);
        let (_, broadcast) =
            resolve_directive_targets(&service, "leader-session", None, Some(&leader.id)).unwrap();
        assert!(broadcast
            .iter()
            .any(|target| target.worker_binding_id == worker.id));
        request.role = Some(TaskBindingRole::Task);
        request.plan_path = None;
        request.normalized_plan_path = None;
        apply_dispatch_parent(&mut request, Some(&worker));
        assert_eq!(request.role, Some(TaskBindingRole::Task));
        assert!(request.plan_path.is_none());
        apply_dispatch_parent(&mut request, None);
        assert_eq!(request.role, Some(TaskBindingRole::Task));
    }

    #[test]
    fn dispatch_envelope_records_the_resolved_provider_and_account() {
        let plan_for = |provider_id: Option<&str>, selection: &str| {
            TaskDispatchService::default()
                .plan(TaskDispatchRequest {
                    cli_tool: Some("claude".to_string()),
                    project_path: "/repo".to_string(),
                    workspace_name: None,
                    profile_id: None,
                    cwd: None,
                    permission_mode: None,
                    model_id: None,
                    provider_id: provider_id.map(str::to_string),
                    provider_account_id: None,
                    provider_selection: Some(selection.to_string()),
                    runtime_kind: Some("local".to_string()),
                    prompt: Some("do it".to_string()),
                    resume_id: None,
                    fork_session_id: None,
                    parent_binding_id: None,
                    parent_session_id: None,
                    parent_tab_id: None,
                })
                .expect("plan dispatch")
        };
        let launched = |provider_id: Option<&str>, account_id: Option<&str>| {
            let mut json = serde_json::json!({
                "taskId": "task", "sessionId": "session", "status": "launching",
                "runtimeKind": "local", "runtimeSource": "default",
            });
            if let Some(provider_id) = provider_id {
                json["providerId"] = provider_id.into();
            }
            if let Some(account_id) = account_id {
                json["providerAccountId"] = account_id.into();
            }
            serde_json::from_value::<LaunchTaskResponse>(json).expect("launch response")
        };

        // 供应商是继承来的：请求里是空的，信封里要存解析出的那一家和它的账号
        let mut inherited = plan_for(None, "inherit");
        assert!(inherited.envelope.provider_id.is_none());
        record_resolved_provider(
            &mut inherited.envelope,
            &launched(Some("provider-a"), Some("default")),
        );
        assert_eq!(
            inherited.envelope.provider_id.as_deref(),
            Some("provider-a")
        );
        assert_eq!(
            inherited.envelope.provider_account_id.as_deref(),
            Some("default")
        );
        assert_eq!(
            inherited.envelope.provider_selection.as_deref(),
            Some("inherit")
        );

        // 原生启动没有解析结果：保留请求原值
        let mut native = plan_for(Some("__system__"), "inherit");
        record_resolved_provider(&mut native.envelope, &launched(None, None));
        assert_eq!(native.envelope.provider_id.as_deref(), Some("__system__"));
        assert!(native.envelope.provider_account_id.is_none());

        // 解析出的是另一家、又没报账号（旧后台）：请求里的账号不能留着套到这家头上
        let mut switched = plan_for(Some("provider-a"), "inherit");
        switched.envelope.provider_account_id = Some("work".to_string());
        record_resolved_provider(&mut switched.envelope, &launched(Some("provider-b"), None));
        assert_eq!(switched.envelope.provider_id.as_deref(), Some("provider-b"));
        assert!(switched.envelope.provider_account_id.is_none());
    }

    #[test]
    fn dispatch_envelope_persists_before_and_after_session_creation() {
        let service = directive_test_service();
        let mut plan = TaskDispatchService::default()
            .plan(TaskDispatchRequest {
                cli_tool: Some("gemini".to_string()),
                project_path: "D:/repo".to_string(),
                workspace_name: Some("workspace-a".to_string()),
                profile_id: Some("profile-a".to_string()),
                cwd: Some("D:/repo".into()),
                permission_mode: Some("default".into()),
                model_id: Some("test-model".into()),
                provider_id: Some("test-provider".into()),
                provider_account_id: None,
                provider_selection: Some("explicit".into()),
                runtime_kind: Some("local".to_string()),
                prompt: Some("implement the task".to_string()),
                resume_id: None,
                fork_session_id: None,
                parent_binding_id: Some("leader-a".to_string()),
                parent_session_id: Some("leader-session".to_string()),
                parent_tab_id: None,
            })
            .expect("plan dispatch");
        let dispatch_task_id = plan.envelope.task_id.clone();
        let binding = service
            .create(CreateTaskBindingRequest {
                title: "repo (gemini)".to_string(),
                role: Some(TaskBindingRole::Task),
                parent_id: Some("leader-a".to_string()),
                plan_path: None,
                normalized_plan_path: None,
                prompt: Some("implement the task".to_string()),
                session_id: None,
                resume_id: None,
                pane_id: None,
                tab_id: None,
                todo_id: None,
                project_path: "D:/repo".to_string(),
                workspace_name: Some("workspace-a".to_string()),
                cli_tool: Some("gemini".to_string()),
                worker_kind: None,
                metadata: None,
            })
            .expect("create pending binding");

        plan.attach_binding_id(binding.id.clone());
        let running = service
            .update(
                &binding.id,
                UpdateTaskBindingRequest {
                    session_id: Some("pty-gemini".to_string()),
                    status: Some(TaskBindingStatus::Running),
                    metadata: Some(dispatch_binding_metadata(&plan.envelope)),
                    ..Default::default()
                },
            )
            .expect("backfill session");

        let envelope = &running.metadata.as_ref().expect("metadata")["dispatchEnvelope"];
        assert_eq!(running.session_id.as_deref(), Some("pty-gemini"));
        assert_eq!(running.status, TaskBindingStatus::Running);
        assert_eq!(envelope["taskId"], dispatch_task_id);
        assert_eq!(envelope["bindingId"], binding.id);
        assert_eq!(envelope["resolvedCliTool"], "gemini");
        // Gemini 在批 2（MCP 补齐）之后接了 MCP；信封如实记录适配器能力。
        assert_eq!(envelope["mcp"]["supported"], true);

        let parsed = dispatch_envelope_from_binding(&running).expect("parse dispatch envelope");
        assert_eq!(parsed.task_id, dispatch_task_id);
        assert_eq!(parsed.binding_id.as_deref(), Some(binding.id.as_str()));
        assert_eq!(parsed.resolved_cli_tool, "gemini");
    }

    #[test]
    fn dispatch_task_environment_exposes_only_valid_dispatch_context() {
        let env = dispatch_task_environment(Some("binding-a"), Some("dispatch-a"))
            .expect("dispatch environment");
        assert_eq!(
            env.get("CC_PANES_TASK_BINDING_ID"),
            Some(&"binding-a".to_string())
        );
        assert_eq!(
            env.get("CC_PANES_DISPATCH_TASK_ID"),
            Some(&"dispatch-a".to_string())
        );
        assert!(dispatch_task_environment(Some("  "), None).is_none());
    }

    #[test]
    fn dispatch_response_backfill_never_resurrects_terminal_binding() {
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Pending),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Running),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(
            dispatch_running_status(TaskBindingStatus::Waiting),
            Some(TaskBindingStatus::Running)
        );
        assert_eq!(dispatch_running_status(TaskBindingStatus::Completed), None);
        assert_eq!(dispatch_running_status(TaskBindingStatus::Failed), None);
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
