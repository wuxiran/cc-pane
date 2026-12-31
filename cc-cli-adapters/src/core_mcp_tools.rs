//! 会话常驻的 ccpanes MCP core 工具清单与 Codex 对应的 `-c` 覆盖

/// 会话常驻的 ccpanes MCP core 工具（docs/103）。
/// `/mcp` 只暴露这些；Codex 再用 `enabled_tools` 做客户端白名单。
/// 名字必须与 orchestrator `#[tool]` 函数名一致，`core_tool_names_all_exist` 守着。
pub const CORE_MCP_TOOLS: &[&str] = &[
    "dispatch_task",
    "retry_task",
    "ask_leader",
    "answer_worker_permission",
    "list_sessions",
    "get_session_status",
    "get_session_output",
    "wait_for_session",
    "submit_to_session",
    "write_to_session",
    "kill_session",
    "list_panes",
    "close_tab",
    "message_tab",
    "create_task_binding",
    "update_task_binding",
    "query_task_bindings",
    "get_task_status",
    "find_task_binding_by_session",
    "delete_task_binding",
    "report_to_leader",
    "send_to_worker",
    "create_workflow",
    "approve_stage",
    "get_workflow_status",
    // 工作台（docs/118、docs/119 §4）：所有会话可读自己的卡、建子任务
    "workbench_list_tasks",
    "workbench_get_task",
    "workbench_create_task",
    "workbench_set_schedule",
    // 标签定时（docs/127）
    "tab_schedule",
    // 工作台画布（右侧 AI 面板等）：读 / 改画布
    "canvas_get",
    "canvas_edit",
    "create_todo",
    "update_todo",
    "query_todos",
    "register_plan_leader",
    "register_plan_worker",
    "reconcile_plan_collaboration",
    "get_plan_collaboration",
    "list_recent_plans",
    "search_plans",
    "set_plan_archived",
    "memory_add",
    "memory_search",
    "memory_get",
    "memory_update",
    "memory_delete",
    "memory_stats",
    "trigger_notification",
    "ccchan_say",
    "send_to_phone",
    "open_ai_panel",
    "update_ai_panel",
    "close_ai_panel",
    "claim_ai_panel",
    "get_ai_panel_events",
    "list_ai_panel_history",
    "list_resume_sessions",
    "list_launch_history",
    "list_skills",
    "list_workspaces",
    "get_workspace",
    "list_projects",
    "list_launch_profiles",
    "open_terminal_tab",
    "list_ssh_machines",
    "check_ssh_machine",
    "gh_pr_status",
    "gh_pr_create",
    "gh_pr_merge",
    "gh_ci_failed_logs",
    "gh_ci_rerun",
    "gh_issue_list",
    "gh_issue_view",
    "list_contacts",
    "message_contact",
    "open_browser_tab",
    "browser_list_tabs",
    "browser_navigate",
    "browser_snapshot",
    "browser_click_element",
    "browser_fill",
    "browser_press_key",
    "browser_scroll",
    "browser_screenshot",
    "browser_close",
];

/// Codex `-c mcp_servers.ccpanes.enabled_tools=[...]`（不含 `-c`）。
pub fn ccpanes_enabled_tools_override() -> String {
    let values = CORE_MCP_TOOLS
        .iter()
        .map(|name| toml::Value::String((*name).to_string()))
        .collect();
    format!(
        "mcp_servers.ccpanes.enabled_tools={}",
        toml::Value::Array(values)
    )
}

/// Codex `-c` override that auto-approves CC-Panes' own MCP tools (issue #64-#4).
/// Only for YOLO launches: `--dangerously-bypass-approvals-and-sandbox` has been
/// observed not to cover MCP tool approval overlays; a worker blocked 85 min on
/// `Allow the ccpanes MCP server to run tool "update_task_binding"?`.
/// Must only be pushed together with a ccpanes url/command override, otherwise
/// Codex sees a server entry without a transport.
pub const CCPANES_TOOLS_AUTO_APPROVE_OVERRIDE: &str =
    "mcp_servers.ccpanes.default_tools_approval_mode=\"approve\"";

#[cfg(test)]
#[path = "core_mcp_tools_tests.rs"]
mod tests;
