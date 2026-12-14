//! daemon 宿主的工具面策略与进门（docs/123 §8.4.1–8.4.2，S8b-1）。
//!
//! - [`DaemonSurfacePolicy`]：每个 MCP 工具、每条 REST 路由 / 挂载点在 daemon 上怎么处理。
//!   S8b-1 只开放只读的部分；写入类回 `NOT_YET_IN_DAEMON_HOST`（`liftedBy: "S8b-2"`），启动类
//!   回同码（`liftedBy: "S9"`），桌面执行的 36 个（集合 D）交给 `UiToolHost`——S8b-3 之前那是
//!   `NoUiTools`，一律 `DESKTOP_NOT_RUNNING`。**没列出的名字一律拒绝**（`liftedBy:
//!   "unclassified"`）：新工具 / 新路由在 daemon 上默认不开放，`policy_tests` 逼作者分类。
//! - [`GateAdmission`]：把本进程的 [`InflightGate`] 包成 crate 的 `Admission` 端口，
//!   `Write` 进门计入排空，`Exempt`（长轮询、转发给桌面的调用）不计入、闸门关着也放行。

use std::sync::Arc;

use axum::http::Method;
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

/// GitHub 的 4 个读：§8.4.2 算只读，但每次在阻塞线程里起 `gh` 子进程，最长 90 s，取消不了
/// （Codex S8b-1 第一轮第 1 条）。任期拆除要等本任期的线程全部退出（`TermSurface::shutdown`），
/// 一个跑着的 `gh` 会把让出 / 丢租约后的拆除拖到 90 s。S8b-1 不开放，等子进程能随任期取消
/// 再挪回只读表；记在 docs/123 §8.4d。它们在 [`S8B2_TOOLS`] 里（策略按那张表拒绝）；这张表
/// 只给 `policy_tests` 钉住「这 4 个不在只读表里」。
#[cfg(test)]
pub const GITHUB_READ_TOOLS: [&str; 4] = [
    "gh_pr_status",
    "gh_ci_failed_logs",
    "gh_issue_list",
    "gh_issue_view",
];

/// 有写入或副作用、S8b-2 才开放的工具：§8.4.2 的 43 个，加上 `check_ssh_machine` 与
/// [`GITHUB_READ_TOOLS`]。
///
/// `check_ssh_machine` 在 §8.4.2 里算只读，但它对没见过的主机按「首次信任」把主机密钥写进
/// `ssh-known-hosts`（`ssh_connection_service.rs`），桌面也写同一个文件。与文档不一致时取安全
/// 的一边：S8b-1 不开放，记在 docs/123 §8.4d。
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
    "set_cli_launcher_override",
    "clear_cli_launcher_override",
    "upsert_mcp_server",
    "remove_mcp_server",
    "import_shared_mcp_from_claude",
    // runner 写
    "upsert_runner_profile",
    "delete_runner_profile",
    "plan_runner_launch",
    "kill_runner_pid",
    "stop_runner",
    // 工作台 / GitHub / 手机
    "workbench_create_task",
    "gh_pr_create",
    "gh_ci_rerun",
    "send_to_phone",
];

/// (c2) 启动类：不管桌面在不在都 `NOT_YET_IN_DAEMON_HOST`，S9 解除（§8.4.2）。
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

/// 本地执行的 REST 路由（路由模板）：健康检查与只读的 7 条（§8.4.2 REST 表的 S8b-1 行）。
pub const S8B1_ROUTES: [&str; 8] = [
    "/api/health",
    "/api/projects",
    "/api/task-status/{task_id}",
    "/api/sessions",
    "/api/session-status/{session_id}",
    "/api/plan/recent",
    "/api/plan/search",
    "/api/memory/recall",
];

/// 本地执行的挂载点：两个 MCP 工具面（工具按上面的表）。
pub const S8B1_MOUNTS: [&str; 2] = ["/mcp", "/mcp-full"];

/// 「尚未开放」的 REST 路由与挂载点，及解除它们的分片。
pub const NOT_YET_ROUTES: [(&str, &str); 20] = [
    // 写入（S8b-2）
    ("/api/write-to-session", "S8b-2"),
    ("/api/submit-to-session", "S8b-2"),
    ("/api/kill-session", "S8b-2"),
    ("/api/terminal/session-started", "S8b-2"),
    ("/api/terminal/session-identity-cleared", "S8b-2"),
    ("/api/task-queue/permission-request", "S8b-2"),
    ("/api/task-queue/permission-request/wait", "S8b-2"),
    ("/api/plan/tag", "S8b-2"),
    ("/api/plan/archive", "S8b-2"),
    ("/api/hook-event", "S8b-2"),
    ("/mcp-hub", "S8b-2"),
    // 经 UI 提供者（S8b-3）
    ("/api/ccchan/say", "S8b-3"),
    // 启动类（S9）
    ("/api/launch-task", "S9"),
    ("/api/retry-dispatched-task", "S9"),
    ("/api/notifications/trigger", "S9"),
    // 桥子路由与重负载门禁（S11）。门禁的透传替身在 src-tauri，daemon 链接不到，见 §8.4d。
    ("/api/heavy-jobs", "S11"),
    ("/acp", "S11"),
    ("/mesh", "S11"),
    ("/automations", "S11"),
    ("/provider-export", "S11"),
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
    if S8B1_ROUTES.contains(&path) || NOT_YET_ROUTES.iter().any(|(route, _)| *route == path) {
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

/// daemon 宿主在 S8b-1 的策略。
#[derive(Debug, Default, Clone, Copy)]
pub struct DaemonSurfacePolicy;

impl HostSurfacePolicy for DaemonSurfacePolicy {
    fn for_tool(&self, name: &str) -> ToolDisposition {
        if S8B1_READ_TOOLS.contains(&name) {
            ToolDisposition::Local
        } else if DESKTOP_OWNED_TOOLS.contains(&name) {
            ToolDisposition::ForwardToDesktop
        } else if LAUNCH_FAMILY_TOOLS.contains(&name) {
            ToolDisposition::Unavailable(Unavailable::not_yet("S9"))
        } else if S8B2_TOOLS.contains(&name) {
            ToolDisposition::Unavailable(Unavailable::not_yet("S8b-2"))
        } else {
            ToolDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED))
        }
    }

    /// 每条路由只注册了一个方法，所以按路径（模板 / 挂载前缀）分类；方法不对的请求放给
    /// axum 回 405。
    fn for_route(&self, _method: &Method, path: &str) -> RouteDisposition {
        let path = classify_path(path);
        if S8B1_ROUTES.contains(&path) || S8B1_MOUNTS.contains(&path) {
            return RouteDisposition::Local;
        }
        let lifted_by = NOT_YET_ROUTES
            .iter()
            .find(|(route, _)| *route == path)
            .map_or(UNCLASSIFIED, |(_, lifted_by)| *lifted_by);
        RouteDisposition::Unavailable(Unavailable::not_yet(lifted_by))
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
            // 不计入排空：长轮询、在桌面执行的转发调用（§8.4.2 转发规则）。
            AdmissionKind::Exempt => Some(AdmissionGuard::unheld()),
            AdmissionKind::Write => self.gate.enter().map(AdmissionGuard::holding),
        }
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
