//! 项目白名单与父会话反查：启动入口校验 `projectPath`、推导调用方所在的会话。
use super::*;

/// Canonical project identity key used by registration and runtime lookups.
pub fn normalize_path(p: &str) -> String {
    project_identity_key(p)
}

pub fn registered_path_matches(registered: &str, requested: &str) -> bool {
    normalize_path(registered) == normalize_path(requested)
}

/// 桌面 `is_project_registered(state, path)` 的服务版：启动管线只拿到这两个服务。
pub fn project_path_is_registered(
    project_service: &ProjectService,
    workspace_service: &WorkspaceService,
    path: &str,
) -> bool {
    // 1. 查 DB projects 表
    if let Ok(projects) = project_service.list_projects() {
        if projects
            .iter()
            .any(|p| registered_path_matches(&p.path, path))
        {
            return true;
        }
    }

    // 2. 查工作空间项目
    if let Ok(workspaces) = workspace_service.list_workspaces() {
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

/// 推导 parent_session_id：当前调用是否来自某个已知 CLI 实例。
/// caller_launch_id 由 MCP URL query 注入；外部 Claude Code 或 REST 直连时为
/// None，结果落到顶层。launch_task、open_terminal_tab 与派发归属共用。
pub fn resolve_parent_session(
    sessions: &dyn LaunchSessionBackend,
    launch_history_service: &LaunchHistoryService,
    caller_launch_id: Option<String>,
) -> Option<String> {
    let caller_launch_id = caller_launch_id?;
    // daemon 模式下会话建在 daemon 进程，必须走 backend 反查；失败再退回
    // launch_history DB（跨进程持久，但异步 backfill 可能尚未落库）。
    if let Some(session_id) = sessions
        .backend()
        .find_session_id_by_launch_id(&caller_launch_id)
        .ok()
        .flatten()
    {
        return Some(session_id);
    }

    match launch_history_service.find_by_launch_id(&caller_launch_id) {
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
