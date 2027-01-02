//! 编排器的 MCP / REST 面（docs/123 S6 第三片自 src-tauri `orchestrator_service` 纯搬移）：
//! `McpToolHandler` 与宿主无关的全部 MCP 工具、REST handler、`build_router`、
//! `mcp_auth_middleware`、`AppState` 与端口定义。桌面专属部分（组合根 `start()`、端口的
//! Tauri 实现、Bot / Mesh / 浏览器工具的函数体）留在 src-tauri，经 `AppState` 的端口接进来；
//! daemon 宿主（S8b）链接同一份代码。全部 133 个工具的声明都在本 crate（S8b-0），
//! `tools/list` 只由本 crate 决定。
//!
//! 子模块沿用原来的 `use super::*` 组织：本文件的导入就是各子模块共用的作用域。

#[path = "service/ui/ai_panel.rs"]
pub mod ai_panel;
#[path = "service/session/binding_outcome.rs"]
pub mod binding_outcome;
#[path = "service/collaboration/binding_tools.rs"]
pub mod binding_tools;
#[path = "service/desktop_owned/bot_tools.rs"]
pub mod bot_tools;
#[path = "service/ui/browser_control.rs"]
pub mod browser_control;
#[path = "service/ui/browser_instruction.rs"]
pub mod browser_instruction;
#[path = "service/desktop_owned/browser_tools.rs"]
pub mod browser_tools;
#[path = "service/ui/canvas.rs"]
pub mod canvas;
#[path = "service/ui/canvas_links.rs"]
pub mod canvas_links;
#[path = "service/context.rs"]
pub mod context;
#[path = "service/create_worktree.rs"]
pub mod create_worktree;
#[path = "service/admin/cursor_bridge_tools.rs"]
pub mod cursor_bridge_tools;
#[path = "service/collaboration/delivery.rs"]
pub mod delivery;
#[path = "service/collaboration/directives.rs"]
pub mod directives;
#[path = "service/dispatch/dispatch.rs"]
pub mod dispatch;
#[path = "service/dispatch_attribution.rs"]
pub mod dispatch_attribution;
#[path = "service/dispatch_retry.rs"]
pub mod dispatch_retry;
#[path = "service/ui/files_panes.rs"]
pub mod files_panes;
#[path = "service/github_tools.rs"]
pub mod github_tools;
#[path = "service/session/history_tools.rs"]
pub mod history_tools;
#[path = "service/host_surface.rs"]
pub mod host_surface;
#[path = "service/session/io_tools.rs"]
pub mod io_tools;
#[path = "service/session/launch.rs"]
pub mod launch;
#[path = "service/session/launch_ports.rs"]
pub mod launch_ports;
#[path = "service/admin/launch_profile_tools.rs"]
pub mod launch_profile_tools;
#[path = "service/session/launch_prompt.rs"]
pub mod launch_prompt;
#[path = "service/session/launch_runtime.rs"]
pub mod launch_runtime;
#[path = "service/session/launch_service.rs"]
pub mod launch_service;
#[path = "service/session/launch_spec.rs"]
pub mod launch_spec;
mod leader_guard;
#[path = "service/admin/mcp_config_tools.rs"]
pub mod mcp_config_tools;
#[path = "service/mcp/handler.rs"]
pub mod mcp_handler;
#[path = "service/admin/memory_todo_skill_tools.rs"]
pub mod memory_todo_skill_tools;
#[path = "service/desktop_owned/mesh_tools.rs"]
pub mod mesh_tools;
#[path = "service/open_terminal_tab.rs"]
pub mod open_terminal_tab;
#[path = "service/collaboration/plan_tools.rs"]
pub mod plan_tools;
#[path = "service/ports.rs"]
pub mod ports;
#[path = "service/collaboration/reports.rs"]
pub mod reports;
#[path = "service/transport/rest_hooks.rs"]
pub mod rest_hooks;
#[path = "service/transport/rest_launch.rs"]
pub mod rest_launch;
#[path = "service/transport/rest_memory.rs"]
pub mod rest_memory;
#[path = "service/transport/rest_plan.rs"]
pub mod rest_plan;
#[path = "service/transport/rest_sessions.rs"]
pub mod rest_sessions;
#[path = "service/admin/runner_tools.rs"]
pub mod runner_tools;
#[path = "service/session/exchange.rs"]
pub mod session_exchange;
#[path = "service/ssh_machine_tools.rs"]
pub mod ssh_machine_tools;
#[path = "service/session/status_wait.rs"]
pub mod status_wait;
#[path = "service/tab_message_recovery.rs"]
pub mod tab_message_recovery;
#[path = "service/tab_messaging.rs"]
pub mod tab_messaging;
#[path = "service/tab_schedule_tools.rs"]
pub mod tab_schedule_tools;
#[path = "service/dispatch/task_status.rs"]
pub mod task_status;
#[path = "service/transfer_tools.rs"]
pub mod transfer_tools;
#[path = "service/transport/auth.rs"]
pub mod transport_auth;
#[path = "service/transport/router.rs"]
pub mod transport_router;
#[path = "service/session/turn_notice.rs"]
pub mod turn_notice;
#[path = "service/workbench_schedule_tools.rs"]
pub mod workbench_schedule_tools;
#[path = "service/workbench_tools.rs"]
pub mod workbench_tools;
#[path = "service/worker_permissions.rs"]
pub mod worker_permissions;
#[path = "service/worker_report_requests.rs"]
pub mod worker_report_requests;
#[path = "service/worker_supervision.rs"]
pub mod worker_supervision;
#[path = "service/workflow_tools.rs"]
pub mod workflow_tools;
#[path = "service/admin/workspace_tools.rs"]
pub mod workspace_tools;
use crate::mcp::{params_collaboration, params_dispatch, params_session};
pub use crate::pending_approval;
pub use ai_panel::*;
use browser_control::*;
use browser_instruction::*;
use cc_panes_core::orchestration::report_delivery_cache::{FailedReportCache, SentReportCache};
pub use context::AppState;
use context::*;
use directives::*;
pub use directives::{PendingDirective, PendingDirectiveMap};
use dispatch::*;
pub use files_panes::switch_launch_profile_in_frontend;
use files_panes::*;
use host_surface::CallerLaunchId;
use io_tools::*;
use launch::*;
use launch_ports::*;
use launch_profile_tools::*;
use launch_prompt::*;
use launch_runtime::*;
use launch_service::*;
use launch_spec::*;
use open_terminal_tab::McpOpenTerminalTabParams;
use params_collaboration::*;
use params_dispatch::*;
use params_session::*;
use ports::events;
use reports::*;
pub use reports::{PendingReportMap, PendingWorkerReport};
use rest_hooks::*;
use rest_launch::*;
pub use rest_launch::{LaunchTaskRequest, LaunchTaskResponse, ProjectInfo, ProjectsResponse};
use rest_memory::*;
use rest_plan::*;
use rest_sessions::*;
use session_exchange::*;
use status_wait::*;
use tab_messaging::McpMessageTabParams;
pub use task_status::TaskStatus;
use task_status::*;
use transport_auth::*;
pub use transport_router::ApiError;

use crate::notification::NotificationRequest;
use crate::rest_rate_limit::{RestEndpoint, RestRateLimiter};
use anyhow::Result;
use axum::{
    extract::{DefaultBodyLimit, Json, Path as AxumPath, Query, Request, State},
    http::{self, HeaderMap, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use cc_cli_adapters::{normalize_cli_command, CORE_MCP_TOOLS};
use cc_memory::models::{
    MemoryCategory, MemoryQuery, MemoryScope, StoreMemoryRequest, UpdateMemoryRequest,
};
use cc_panes_core::events::{PipeEventKind, PipeEventPhase};
use cc_panes_core::models::settings::CliLauncherOverride;
use cc_panes_core::models::shared_mcp::{
    BridgeMode, SharedMcpConfig, SharedMcpServerConfig, SharedMcpServerStatus,
};
use cc_panes_core::models::task_binding::{
    CreateTaskBindingRequest, TaskBinding, TaskBindingQueryResult, TaskBindingRole,
    TaskBindingStatus, UpdateTaskBindingRequest,
};
use cc_panes_core::models::todo::{
    CreateTodoRequest, TodoPriority, TodoQuery, TodoScope, TodoStatus, UpdateTodoRequest,
};
use cc_panes_core::models::{
    CliTool, LaunchProfile, LaunchProfileDraft, LaunchProfileMcpMode, LaunchProfileMcpPolicy,
    LaunchProfilePreviewRequest, LaunchProfileResolution, LaunchProfileSkillMode,
    LaunchProfileSkillPolicy, LaunchProviderSelection, SshConnectionInfo, Workspace,
};
use cc_panes_core::models::{
    CreateSessionRequest as CoreCreateSessionRequest, CursorBridgeAction, CursorBridgeModelPref,
    CursorBridgeModelTarget, CursorBridgeSessionControl, CursorBridgeSessionMode, PortReservation,
    RunnerInstance, RunnerInstanceStatus, RunnerProfile, RunnerStartResult, RunnerStartStatus,
    TaskDispatchEnvelope, TaskDispatchPlan, TaskDispatchRequest,
};
use cc_panes_core::services::mcp_config_service::McpServerConfig;
use cc_panes_core::services::session_launch::TerminalBackendKind;
use cc_panes_core::services::terminal_service::{
    wrap_bracketed_paste, KillReason, SessionStatus, SessionStatusInfo,
};
use cc_panes_core::services::TerminalBackend;
use cc_panes_core::services::{
    dispatch_permission_yolo_mode, resolve_dispatch_cwd, CursorBridgeCreateSpec, CursorBridgeHub,
    CursorBridgeService, TaskDispatchService,
};
use cc_panes_core::services::{
    ExternalSkillRegistry, LaunchHistoryService, LaunchProfileService, MemoryService,
    ProjectService, ProviderService, SessionRestoreService, SettingsService, SharedMcpService,
    SkillService, SpecService, SshMachineService, TaskQueueService, TerminalService, TodoService,
    WorkspaceService,
};
use cc_panes_core::services::{PipeEventRequest, PipeEventService};
use cc_panes_core::utils::{mint_birth_anchors, simplify_path_str};
use cc_panes_core::utils::{validate_command, validate_mcp_name, validate_path, AppPaths};
use rmcp::{
    handler::server::router::tool::ToolRouter,
    handler::server::wrapper::Parameters,
    model::{Extensions, ServerCapabilities, ServerInfo},
    tool, tool_router, ServerHandler,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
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
    pub async fn acquire(&self, profile_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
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

/// 访客令牌调用方（`mcp_auth_middleware` 校验后插进 HTTP 请求扩展，rmcp 把 `Parts` 交给工具）。
pub fn caller_guest_from_extensions(
    extensions: &Extensions,
) -> Option<crate::remote_access::GuestCaller> {
    extensions
        .get::<http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<crate::remote_access::GuestCaller>())
        .or_else(|| extensions.get::<crate::remote_access::GuestCaller>())
        .cloned()
}

/// 调用方 launchId：访客令牌调用方固定取授权里的值（URL 上的 `launchId` 不认，防冒充）；
/// 否则取 MCP URL 上的 `launchId=`。
pub fn caller_launch_id_from_extensions(extensions: &Extensions) -> Option<String> {
    if let Some(guest) = caller_guest_from_extensions(extensions) {
        return Some(guest.launch_id);
    }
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

/// MCP URL 上的 `acpChatId=bot-<id>` → 调用方 Bot id（调用方是 Bot 时）。
pub fn caller_bot_from_extensions(extensions: &Extensions) -> Option<String> {
    if caller_guest_from_extensions(extensions).is_some() {
        return None;
    }
    extensions
        .get::<http::request::Parts>()
        .and_then(|parts| parts.uri.query())
        .and_then(|query| {
            query.split('&').find_map(|pair| {
                let value = pair.strip_prefix("acpChatId=")?;
                let value = urlencoding::decode(value).ok()?.into_owned();
                value
                    .strip_prefix(crate::dispatch_attribution::BOT_CHAT_PREFIX)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string)
            })
        })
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
pub enum McpSurface {
    Core,
    Full,
}

/// 编排端口上 MCP 工具面的挂载点：`/mcp` 是注入给 CLI 会话的 core 面，
/// `/mcp-full` 是全量面（ctl / UI）。`build_router` 按此表挂载，拆分护栏按此表出快照。
pub const MCP_SURFACE_MOUNTS: [(&str, McpSurface); 2] =
    [("/mcp", McpSurface::Core), ("/mcp-full", McpSurface::Full)];

/// MCP 工具处理器
#[derive(Clone)]
pub struct McpToolHandler {
    pub state: AppState,
    pub tool_router: ToolRouter<McpToolHandler>,
    pub surface: McpSurface,
}

impl McpToolHandler {
    /// 全量工具面（`/mcp-full`）。
    pub fn new(state: AppState) -> Self {
        Self::for_surface(state, McpSurface::Full)
    }

    /// 按工具面构造 handler；工具集合只由 [`Self::router_for_surface`] 决定。
    pub fn for_surface(state: AppState, surface: McpSurface) -> Self {
        Self {
            state,
            tool_router: Self::router_for_surface(surface),
            surface,
        }
    }

    /// 某个工具面实际暴露的路由（纯函数，生产与拆分护栏共用同一推导）：
    /// Full = 全量；Core = 全量减去不在 [`CORE_MCP_TOOLS`] 里的。
    /// 与宿主无关（S8b-0 起没有宿主注入的路由），桌面与 daemon 的目录按构造相同。
    pub fn router_for_surface(surface: McpSurface) -> ToolRouter<Self> {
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
    pub fn workspace_of_project(&self, path: &str) -> Option<String> {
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
    pub fn caller_launch_record(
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
    pub fn tool_router() -> ToolRouter<Self> {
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
            + Self::canvas_tool_router()
            + Self::history_tool_router()
            + Self::session_io_tool_router()
            + Self::binding_tool_router()
            + Self::plan_tool_router()
            + Self::workbench_tool_router()
            + Self::workbench_schedule_tool_router()
            + Self::tab_schedule_tool_router()
            // docs/123 S8b-0：函数体只在桌面的 17 个（经 `UiToolHost`）。
            + Self::bot_tool_router()
            + Self::mesh_tool_router()
            + Self::browser_tool_router()
    }
}

// ============ 路径白名单 ============

use cc_panes_core::services::session_launch::{
    normalize_path, project_path_is_registered, registered_path_matches,
};

pub fn mark_project_path_seen(seen: &mut HashSet<String>, path: &str) -> bool {
    seen.insert(normalize_path(path))
}

/// 检查项目路径是否在已注册列表中（DB 项目 + 工作空间项目）
pub fn is_project_registered(state: &AppState, path: &str) -> bool {
    project_path_is_registered(&state.project_service, &state.workspace_service, path)
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
