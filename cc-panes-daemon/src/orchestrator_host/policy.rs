//! daemon 宿主的工具面策略与进门（docs/123 §8.4.1–8.4.2，S8b-1）。
//!
//! - [`DaemonSurfacePolicy`]：每个 MCP 工具、每条 REST 路由 / 挂载点在 daemon 上怎么处理。
//!   只读与启动工具使用本任期的服务；桌面执行的 41 个（集合 D）由 `UiToolHost` 经 control 通道
//!   转发给主桌面。**没列出的名字一律拒绝**（`liftedBy:
//!   "unclassified"`）：新工具 / 新路由在 daemon 上默认不开放，`policy_tests` 逼作者分类。
//! - [`GateAdmission`]：把本进程的 [`InflightGate`] 包成 crate 的 `Admission` 端口，
//!   `Write` 与 `Forwarded`（转发给桌面的调用）进门计入排空、闸门关着就拒；`ForwardedWait`
//!   闸门关着就拒、不计入；`Exempt`（长轮询）不计入、闸门关着也放行。

use std::sync::{Arc, Weak};

use axum::http::Method;
use cc_panes_core::services::SharedMcpService;
use cc_panes_orchestrator::service::host_surface::{
    Admission, AdmissionGuard, AdmissionKind, HostSurfacePolicy, RouteDisposition, ToolDisposition,
    Unavailable, DESKTOP_OWNED_TOOLS,
};

use super::gate::InflightGate;

/// S8b-1 在 daemon 上本地执行的只读工具（§8.4.2「只读的 43 个」去掉 `check_ssh_machine`
/// 与 4 个 GitHub 读，见 [`S8B2_TOOLS`]）。
pub const S8B1_READ_TOOLS: [&str; 38] = [
    // 会话读
    "get_session_output",
    "get_session_status",
    "wait_for_session",
    "list_sessions",
    // 绑定 / plan 读
    "find_task_binding_by_session",
    "get_task_dispatch",
    "query_task_bindings",
    "get_plan_collaboration",
    "list_recent_plans",
    "search_plans",
    // memory / todo / skill 读
    "memory_search",
    "memory_get",
    "memory_stats",
    "query_todos",
    "list_skills",
    "list_external_skills",
    // 工作空间 / 启动档 / MCP 配置读
    "list_projects",
    "list_workspaces",
    "get_workspace",
    "scan_directory",
    "list_launch_profiles",
    "list_cli_launcher_overrides",
    "list_mcp_servers",
    "get_mcp_server",
    "get_shared_mcp_config",
    // runner 读
    "list_runner_profiles",
    "list_workspace_port_reservations",
    "list_active_runners",
    "list_port_conflicts",
    // 历史
    "list_launch_history",
    "list_resume_sessions",
    "list_claude_sessions",
    "list_ai_panel_history",
    // 工作台读
    "workbench_list_tasks",
    "workbench_get_task",
    // 状态
    "get_task_status",
    "get_workflow_status",
    // SSH 读
    "list_ssh_machines",
];

/// 与本任期一起取消的 GitHub 读取。
#[cfg(test)]
pub const GITHUB_READ_TOOLS: [&str; 4] = [
    "gh_pr_status",
    "gh_ci_failed_logs",
    "gh_issue_list",
    "gh_issue_view",
];

/// 宿主可以写入后启用的工具。共享 MCP 导入必须交给持有可写配置的桌面。
pub const S8B2_TOOLS: [&str; 48] = [
    "check_ssh_machine",
    "gh_pr_status",
    "gh_ci_failed_logs",
    "gh_issue_list",
    "gh_issue_view",
    // 会话 I/O
    "write_to_session",
    "submit_to_session",
    "kill_session",
    // 绑定 / plan 写
    "create_task_binding",
    "update_task_binding",
    "delete_task_binding",
    "register_plan_leader",
    "register_plan_worker",
    "register_plan_child",
    "reconcile_plan_collaboration",
    "set_plan_archived",
    // 协作
    "report_to_leader",
    "ask_leader",
    "answer_worker_permission",
    "send_to_worker",
    "delivery_queue",
    // 跨面板（U4：由 (b) 改为 (a)，在 daemon 执行；排队与补投在 S8b-2）
    "message_tab",
    // memory / todo 写
    "memory_add",
    "memory_update",
    "memory_delete",
    "create_todo",
    "update_todo",
    // 工作空间 / 启动档 / MCP 配置写
    "create_workspace",
    "add_project_to_workspace",
    "set_workspace_archived",
    "set_workspace_project_archived",
    "update_workspace_path",
    "create_runtime_config",
    "delete_launch_profile",
    "bind_workspace_launch_profile",
    "upsert_mcp_server",
    "remove_mcp_server",
    // runner 写
    "upsert_runner_profile",
    "delete_runner_profile",
    "plan_runner_launch",
    "kill_runner_pid",
    "stop_runner",
    // 工作台 / GitHub / 手机
    "workbench_create_task",
    "workbench_set_schedule",
    "tab_schedule",
    "gh_pr_create",
    "gh_ci_rerun",
    "send_to_phone",
];

/// S9 启动类在本任期通过共享启动管线执行。
pub const LAUNCH_FAMILY_TOOLS: [&str; 9] = [
    "dispatch_task",
    "retry_task",
    "launch_task",
    "open_terminal_tab",
    "start_runner",
    "create_worktree",
    "cursor_bridge",
    "create_workflow",
    "approve_stage",
];

/// 交给 REST handler 的路由。ccchan 在鉴权、限流、参数归一化后经 UI 工具端口转发。
pub const LOCAL_ROUTES: [&str; 25] = [
    "/api/notifications/trigger",
    "/api/write-to-session",
    "/api/submit-to-session",
    "/api/kill-session",
    "/api/terminal/session-started",
    "/api/terminal/session-identity-cleared",
    "/api/task-queue/permission-request",
    "/api/task-queue/permission-request/wait",
    "/api/plan/tag",
    "/api/plan/archive",
    "/api/hook-event",
    "/api/internal/orchestration-write",
    "/api/workflow-approvals",
    "/api/workflow-approvals/approve",
    "/api/launch-task",
    "/api/retry-dispatched-task",
    "/api/ccchan/say",
    "/api/health",
    "/api/projects",
    "/api/task-status/{task_id}",
    "/api/sessions",
    "/api/session-status/{session_id}",
    "/api/plan/recent",
    "/api/plan/search",
    "/api/memory/recall",
];

/// 挂载点（`nest_service`）前缀。挂载点下的请求在 crate 的 middleware 里拿不到
/// `MatchedPath`，传进来的是原始路径（`/acp/anything`），按前缀归到挂载点再分类。
pub const MOUNTS: [&str; 8] = [
    "/mcp",
    "/mcp-full",
    "/mcp-hub",
    "/api/heavy-jobs",
    "/acp",
    "/mesh",
    "/automations",
    "/provider-export",
];

/// 路由模板或挂载前缀：精确命中优先，否则落在哪个挂载点下就算哪个。
fn classify_path(path: &str) -> &str {
    if LOCAL_ROUTES.contains(&path) {
        return path;
    }
    MOUNTS
        .iter()
        .find(|mount| {
            path.strip_prefix(**mount)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .copied()
        .unwrap_or(path)
}

/// 没列出的工具 / 路由：拒绝，并标明它没有被分类。
pub const UNCLASSIFIED: &str = "unclassified";

/// 未分类的工具和路由保持关闭，存储降级时单独拒绝记忆库写入。
#[derive(Debug, Default, Clone)]
pub struct DaemonSurfacePolicy {
    pub(super) memory_degraded: bool,
    pub(super) shared_mcp_owner: Option<Weak<SharedMcpService>>,
}

impl HostSurfacePolicy for DaemonSurfacePolicy {
    fn for_tool(&self, name: &str) -> ToolDisposition {
        if self.memory_degraded && matches!(name, "memory_add" | "memory_update" | "memory_delete")
        {
            return ToolDisposition::Unavailable(Unavailable::memory_storage());
        }
        if matches!(
            name,
            "get_shared_mcp_status"
                | "upsert_shared_mcp_server"
                | "remove_shared_mcp_server"
                | "start_shared_mcp_server"
                | "stop_shared_mcp_server"
                | "restart_shared_mcp_server"
        ) && self
            .shared_mcp_owner
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|owner| owner.owns_processes())
        {
            return ToolDisposition::Local;
        }
        if S8B1_READ_TOOLS.contains(&name)
            || LAUNCH_FAMILY_TOOLS.contains(&name)
            || S8B2_TOOLS.contains(&name)
        {
            ToolDisposition::Local
        } else if DESKTOP_OWNED_TOOLS.contains(&name) {
            ToolDisposition::ForwardToDesktop
        } else {
            ToolDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED))
        }
    }

    /// 每条路由只注册了一个方法，所以按路径（模板 / 挂载前缀）分类；方法不对的请求放给
    /// axum 回 405。
    fn for_route(&self, _method: &Method, path: &str) -> RouteDisposition {
        let path = classify_path(path);
        if LOCAL_ROUTES.contains(&path) || MOUNTS.contains(&path) {
            return RouteDisposition::Local;
        }
        RouteDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED))
    }
}

/// 本进程的在途闸门作为 crate 的进门端口（§8.4.1 `admission`）。
pub struct GateAdmission {
    gate: Arc<InflightGate>,
}

impl GateAdmission {
    pub fn new(gate: Arc<InflightGate>) -> Self {
        Self { gate }
    }
}

impl Admission for GateAdmission {
    fn enter(&self, kind: AdmissionKind) -> Option<AdmissionGuard> {
        match kind {
            // 不计入排空：长轮询（§8.4.2）。
            AdmissionKind::Exempt => Some(AdmissionGuard::unheld()),
            // Forwarded calls run their side effect in the desktop. Teardown cancels a
            // pending forward, so new ones stop at the closed gate and admitted ones
            // are drained like writes (within the same drain budget).
            AdmissionKind::Write | AdmissionKind::Forwarded => {
                self.gate.enter().map(AdmissionGuard::holding)
            }
            // A long reply wait would hold every drain to its deadline: refused once
            // closed, not counted.
            AdmissionKind::ForwardedWait => self.gate.is_open().then(AdmissionGuard::unheld),
        }
    }
}

#[test]
fn retired_shared_mcp_tools_follow_the_desktop_again() {
    let dir = tempfile::tempdir().unwrap();
    let paths = cc_panes_core::utils::AppPaths::with_config_dir(
        dir.path().join("config"),
        Some(dir.path().to_string_lossy().into_owned()),
    );
    let owner = Arc::new(SharedMcpService::new(&paths));
    let policy = DaemonSurfacePolicy {
        shared_mcp_owner: Some(Arc::downgrade(&owner)),
        ..Default::default()
    };
    let tool = "start_shared_mcp_server";
    assert_eq!(policy.for_tool(tool), ToolDisposition::ForwardToDesktop);
    owner.claim_processes().unwrap();
    assert_eq!(policy.for_tool(tool), ToolDisposition::Local);
    let old_term = policy.clone();
    owner.revoke_daemon_ownership();
    assert_eq!(old_term.for_tool(tool), ToolDisposition::ForwardToDesktop);
    assert_eq!(
        old_term.for_tool("get_shared_mcp_config"),
        ToolDisposition::Local
    );
    drop(owner);
    assert_eq!(policy.for_tool(tool), ToolDisposition::ForwardToDesktop);
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
