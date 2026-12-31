//! An explicitly read-only plan leader can inspect and coordinate. Arbitrary
//! shell commands and third-party tools cannot be classified as read-only.
use super::*;

fn coordination(name: &str) -> bool {
    matches!(
        name,
        "get_session_output"
            | "get_session_status"
            | "wait_for_session"
            | "list_sessions"
            | "list_panes"
            | "find_task_binding_by_session"
            | "get_task_dispatch"
            | "query_task_bindings"
            | "get_plan_collaboration"
            | "list_recent_plans"
            | "search_plans"
            | "memory_search"
            | "memory_get"
            | "query_todos"
            | "list_projects"
            | "list_workspaces"
            | "get_workspace"
            | "list_launch_profiles"
            | "list_launch_history"
            | "get_task_status"
            | "get_workflow_status"
            | "workbench_list_tasks"
            | "workbench_get_task"
            | "dispatch_task"
            | "retry_task"
            | "send_to_worker"
            | "ask_leader"
            | "report_to_leader"
            | "answer_worker_permission"
            | "register_plan_worker"
            | "reconcile_plan_collaboration"
            | "delivery_queue"
            | "gh_pr_status"
            | "gh_ci_failed_logs"
            | "gh_issue_list"
            | "gh_issue_view"
    )
}

fn native_allowed(tool: &str) -> bool {
    match tool.strip_prefix("mcp__ccpanes__") {
        Some(name) => coordination(name) || name == "update_task_binding",
        None => matches!(
            tool,
            "Read"
                | "Glob"
                | "Grep"
                | "LS"
                | "AskUserQuestion"
                | "TodoWrite"
                | "ToolSearch"
                | "WebSearch"
                | "WebFetch"
        ),
    }
}

pub(super) fn native_denied(state: &AppState, session: &str, payload: &serde_json::Value) -> bool {
    let name = payload
        .get("tool_name")
        .and_then(|n| n.as_str())
        .unwrap_or_default();
    if native_allowed(name) {
        return false;
    }
    match state.task_binding_service.read_only_leader(session) {
        Ok(value) => value.is_some(),
        Err(error) => {
            warn!(%error,"could not resolve leader policy");
            false
        }
    }
}

pub(super) fn check_mcp(
    state: &AppState,
    ext: &Extensions,
    name: &str,
    args: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Result<(), String> {
    if coordination(name) {
        return Ok(());
    }
    let Some(launch) = caller_launch_id_from_extensions(ext) else {
        return Ok(());
    };
    let Some(session) = lookup_caller_session(state, &launch)? else {
        return Ok(());
    };
    let Some(id) = state.task_binding_service.read_only_leader(&session)? else {
        return Ok(());
    };
    if name == "update_task_binding"
        && args.is_some_and(|args| {
            args.get("id").and_then(|v| v.as_str()) == Some(id.as_str())
                && args.iter().all(|(key, value)| {
                    value.is_null()
                        || matches!(
                            key.as_str(),
                            "id" | "status" | "completionSummary" | "progress" | "exitCode"
                        )
                })
        })
    {
        return Ok(());
    }
    Err(format!(
        "只读 leader 禁止使用 {name}，请派发 worker 完成写操作"
    ))
}

#[cfg(test)]
#[path = "leader_guard_tests.rs"]
mod tests;
