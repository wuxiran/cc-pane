pub mod acp;
pub mod acp_handoff;
pub mod agent_sessions;
pub mod attachments;
pub mod automations;
pub mod device;
pub mod fork_review;
pub mod git;
pub mod history;
pub mod journal;
pub mod launch_profiles;
pub mod local_history;
pub mod mcp;
pub mod memory;
pub mod mesh;
pub mod plans;
pub mod process;
pub mod provider_export;
pub mod push;
pub mod quick_commands;
pub mod resources;
pub mod runner;
pub mod skill_library;
pub mod skills;
pub mod ssh_machines;
pub mod static_files;
pub mod system;
pub mod tab_schedules;
pub mod task_verification;
pub mod terminal;
pub mod transfers;
pub mod usage_stats;
pub mod web_sessions;
pub mod workflow;
mod workflow_approvals;

#[cfg(test)]
mod auth_tests;
#[cfg(test)]
mod db_read_only_tests;
#[cfg(test)]
mod db_write_permit_tests;
#[cfg(test)]
mod delivery_tests;

use axum::{
    extract::State,
    middleware,
    routing::{any, delete, get, patch, post, put},
    Router,
};

use crate::state::AppState;
use crate::ws_handler::ws_upgrade;

/// `/api/health` 响应体。`storageDegraded` 为 true 表示记忆库退回了内存库、
/// 退出后数据不会保存（详情见服务端 error 日志；公开探针不暴露路径/错误）。
///
/// `dbReadOnly` / `dbReadOnlyReason` / `schemaVersion`（docs/123 S2b）：随附模式下 data.db
/// 只读时为真（例如库比 web 旧：先启动桌面完成升级）；migrate 模式恒为假、版本为 null。
fn health_body(
    storage: &cc_panes_core::models::storage_health::StorageHealth,
    db_access: &crate::db_access::DbAccess,
) -> serde_json::Value {
    let mut body = serde_json::json!({ "ok": true, "storageDegraded": storage.is_degraded() });
    if let (Some(body), serde_json::Value::Object(fields)) =
        (body.as_object_mut(), db_access.health_fields())
    {
        body.extend(fields);
    }
    body
}

/// Build the axum router with all routes.
pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        .nest(
            "/api",
            fork_review::router().merge(task_verification::router()),
        )
        .route("/api/sessions", post(terminal::create_session))
        .route(
            "/api/terminal/path-link/resolve",
            post(terminal::resolve_terminal_path_link),
        )
        .route("/api/launches/{launch_id}", delete(terminal::cancel_launch))
        .route("/api/sessions", get(terminal::list_sessions))
        .route(
            "/api/sessions/prepare-claude-relaunch",
            post(terminal::prepare_claude_relaunch),
        )
        .route(
            "/api/sessions/adoption-snapshot",
            get(terminal::get_adoption_snapshot),
        )
        .route(
            "/api/sessions/live-by-resume",
            get(terminal::live_session_by_resume),
        )
        .route(
            "/api/sessions/{id}/status",
            get(terminal::get_session_status),
        )
        .route(
            "/api/sessions/{id}/output",
            get(terminal::get_session_output),
        )
        .route(
            "/api/sessions/{id}/snapshot",
            get(terminal::get_session_snapshot),
        )
        .route(
            "/api/sessions/{id}/recovery-snapshot",
            get(terminal::get_session_recovery_snapshot),
        )
        .route("/api/sessions/{id}/write", post(terminal::write_session))
        .route("/api/sessions/{id}/submit", post(terminal::submit_session))
        .route("/api/sessions/{id}/resize", post(terminal::resize_session))
        .route(
            "/api/sessions/{id}/switch-profile",
            post(acp::switch_session_profile),
        )
        .route("/api/sessions/{id}/adopt", post(terminal::adopt_session))
        .route(
            "/api/sessions/{id}/release",
            post(terminal::release_session),
        )
        .route("/api/sessions/{id}", delete(terminal::kill_session))
        .route("/api/launch-history", get(history::list_launch_history))
        .route("/api/launch-history", post(history::add_launch_history))
        .route("/api/launch-history", delete(history::clear_launch_history))
        .route(
            "/api/launch-history/by-pty",
            get(history::find_launch_history_by_pty_session),
        )
        .route(
            "/api/launch-history/by-resume",
            get(history::find_launch_history_by_resume_session),
        )
        .route(
            "/api/launch-history/by-launch",
            get(history::find_launch_history_by_launch_id),
        )
        .route(
            "/api/launch-history/touch-by-session",
            post(history::touch_launch_by_session),
        )
        .route(
            "/api/launch-history/by-pty/resume",
            patch(history::update_launch_resume_by_pty),
        )
        .route(
            "/api/launch-history/by-pty/last-prompt",
            patch(history::update_launch_last_prompt_by_pty),
        )
        .route(
            "/api/launch-history/session-started",
            patch(history::update_launch_session_started),
        )
        .route(
            "/api/launch-history/session-started/upsert",
            put(history::upsert_launch_session_started),
        )
        .route(
            "/api/launch-history/{id}",
            delete(history::delete_launch_history),
        )
        .route(
            "/api/launch-history/{id}/session-id",
            patch(history::update_launch_session_id),
        )
        .route(
            "/api/launch-history/{id}/resume-source",
            patch(history::update_launch_resume_source),
        )
        .route(
            "/api/launch-history/{id}/last-prompt",
            patch(history::update_launch_last_prompt),
        )
        .route("/api/session-state", get(history::read_session_state))
        .route(
            "/api/terminal-sessions",
            get(history::load_terminal_sessions),
        )
        .route(
            "/api/terminal-sessions",
            put(history::save_terminal_sessions),
        )
        .route(
            "/api/terminal-sessions",
            delete(history::clear_terminal_sessions),
        )
        .route(
            "/api/terminal-sessions/prune",
            post(history::prune_terminal_sessions),
        )
        .route(
            "/api/terminal-sessions/{session_id}/output",
            get(history::load_session_output),
        )
        .route(
            "/api/terminal-sessions/{session_id}/output",
            post(history::save_session_output),
        )
        .route(
            "/api/terminal-sessions/{session_id}/output",
            delete(history::clear_session_output),
        )
        .route("/api/layout-snapshot", put(history::save_layout_snapshot))
        .route(
            "/api/layout-snapshot/{profile_id}",
            get(history::load_layout_snapshot),
        )
        .route(
            "/api/layout-snapshot/{profile_id}",
            delete(history::clear_layout_snapshot),
        )
        .route(
            "/api/workspace-snapshots/{workspace_id}",
            get(history::list_workspace_snapshots),
        )
        .route(
            "/api/workspace-snapshots/{workspace_id}/{snapshot_id}",
            get(history::get_workspace_snapshot),
        )
        .route(
            "/api/workspace-snapshots/{workspace_id}/{snapshot_id}",
            delete(history::delete_workspace_snapshot),
        )
        .route(
            "/api/workspace-snapshots/{workspace_id}/{snapshot_id}/restore",
            post(history::restore_workspace_snapshot),
        )
        .route("/api/git/branch", get(git::get_git_branch))
        .route("/api/git/repo-info", get(git::get_git_repo_info))
        .route("/api/git/status", get(git::get_git_status))
        .route("/api/git/file-statuses", get(git::get_git_file_statuses))
        .route("/api/git/ignored-paths", get(git::get_git_ignored_paths))
        .route("/api/git/log", get(git::get_git_log))
        .route("/api/git/branches", get(git::get_git_local_branches))
        .route("/api/git/changed-files", get(git::get_git_changed_files))
        .route("/api/git/commit-files", get(git::list_git_commit_files))
        .route("/api/git/branch-review", get(git::get_git_branch_review))
        .route("/api/git/diff", post(git::get_git_diff))
        .route("/api/git/conflicts", get(git::get_git_conflicts))
        .route(
            "/api/git/conflict-versions",
            get(git::get_git_conflict_versions),
        )
        .route("/api/git/resolve-conflict", post(git::resolve_git_conflict))
        .route("/api/git/pull", post(git::git_pull))
        .route("/api/git/push", post(git::git_push))
        .route("/api/git/fetch", post(git::git_fetch))
        .route("/api/git/stash", post(git::git_stash))
        .route("/api/git/stash-pop", post(git::git_stash_pop))
        .route("/api/git/clone", post(git::git_clone))
        .route("/api/worktrees/is-git-repo", get(git::is_git_repo))
        .route("/api/worktrees", get(git::list_worktrees))
        .route("/api/worktrees", post(git::add_worktree))
        .route("/api/worktrees/fork", post(git::fork_chat_worktree))
        .route("/api/worktrees", delete(git::remove_worktree))
        .route("/api/runtime/cwd", get(system::get_app_cwd))
        .route("/api/cli-tools", get(system::list_cli_tools))
        .route(
            "/api/cli-injection-profiles",
            get(system::get_cli_injection_profiles),
        )
        .route("/api/device/info", get(device::get_device_info))
        .route("/api/auth/sessions", get(web_sessions::list_sessions))
        .route(
            "/api/auth/sessions/{id}",
            delete(web_sessions::revoke_session),
        )
        .route("/api/auth/revoke-others", post(web_sessions::revoke_others))
        .route("/api/environment", get(device::get_environment))
        // 手机推送登记（仅设备令牌）
        .route(
            "/api/push/register",
            post(push::register).delete(push::unregister),
        )
        .route("/api/push/watch", post(push::watch))
        .route("/api/push/status", get(push::status))
        .route("/api/project-cli-hooks", get(system::get_project_cli_hooks))
        .route(
            "/api/project-cli-hooks",
            put(system::set_project_cli_hook_enabled),
        )
        .route("/api/processes/claude", get(process::scan_claude_processes))
        .route(
            "/api/processes/claude",
            post(process::kill_claude_processes),
        )
        .route(
            "/api/processes/claude/{pid}",
            delete(process::kill_claude_process),
        )
        .route("/api/journal/session", post(journal::add_journal_session))
        .route("/api/journal/index", get(journal::get_journal_index))
        .route("/api/journal/recent", get(journal::get_recent_journal))
        .route(
            "/api/claude/sessions",
            get(agent_sessions::list_claude_sessions),
        )
        .route(
            "/api/claude/sessions/all",
            get(agent_sessions::list_all_claude_sessions),
        )
        .route(
            "/api/codex/sessions",
            get(agent_sessions::list_codex_sessions),
        )
        .route(
            "/api/opencode/sessions",
            get(agent_sessions::list_opencode_sessions),
        )
        .route("/api/runner/profiles", get(runner::list_profiles))
        .route("/api/runner/profiles", put(runner::upsert_profile))
        .route("/api/runner/profiles/{id}", get(runner::get_profile))
        .route("/api/runner/profiles/{id}", delete(runner::delete_profile))
        .route(
            "/api/runner/profiles/{profile_id}/launch-plan",
            get(runner::plan_launch),
        )
        .route(
            "/api/runner/instances/active",
            get(runner::list_active_instances),
        )
        .route(
            "/api/runner/ports/conflicts",
            post(runner::list_port_conflicts),
        )
        .route(
            "/api/runner/instances/register-for-session",
            post(runner::register_for_session),
        )
        .route(
            "/api/runner/instances/register-implicit",
            post(runner::register_implicit_instance),
        )
        .route(
            "/api/runner/instances/{instance_id}/port-claims",
            post(runner::refresh_port_claims),
        )
        .route(
            "/api/runner/instances/{instance_id}/mark-exited",
            post(runner::mark_instance_exited),
        )
        .route(
            "/api/runner/instances/{instance_id}/kill",
            post(runner::kill_instance),
        )
        .route("/api/runner/pids/kill", post(runner::kill_pid))
        .route("/api/skills", get(skills::list_skills))
        .route("/api/skills", put(skills::save_skill))
        .route("/api/skills", delete(skills::delete_skill))
        .route("/api/skills/copy", post(skills::copy_skill))
        .route("/api/skills/{name}", get(skills::get_skill))
        .route("/api/external-skills", get(skills::list_external_skills))
        .route("/api/user-skills", get(skills::list_user_skills))
        .route(
            "/api/user-skills/{skill_id}",
            delete(skills::remove_user_skill),
        )
        .route("/api/skill-library", get(skill_library::list))
        .route("/api/skill-library/found", get(skill_library::found))
        .route("/api/skill-library/probe", post(skill_library::probe))
        .route("/api/skill-library/install", post(skill_library::install))
        .route("/api/skill-library/check", post(skill_library::check))
        .route("/api/skill-library/update", post(skill_library::update))
        .route("/api/skill-library/remove", post(skill_library::remove))
        .route("/api/skill-library/import", post(skill_library::import))
        .route("/api/skill-library/{id}", get(skill_library::read))
        .route("/api/ssh-machines", get(ssh_machines::list_ssh_machines))
        .route("/api/ssh-machines", post(ssh_machines::add_ssh_machine))
        .route("/api/ssh-machines", put(ssh_machines::update_ssh_machine))
        .route("/api/ssh-machines/{id}", get(ssh_machines::get_ssh_machine))
        .route(
            "/api/ssh-machines/{id}",
            delete(ssh_machines::remove_ssh_machine),
        )
        .route(
            "/api/ssh-machines/{id}/check",
            post(ssh_machines::check_ssh_connectivity),
        )
        .route(
            "/api/launch-profiles",
            get(launch_profiles::list_launch_profiles),
        )
        .route(
            "/api/launch-profiles",
            post(launch_profiles::create_launch_profile),
        )
        .route(
            "/api/launch-profiles/{id}",
            get(launch_profiles::get_launch_profile),
        )
        .route(
            "/api/launch-profiles/{id}",
            put(launch_profiles::update_launch_profile),
        )
        .route(
            "/api/launch-profiles/{id}",
            delete(launch_profiles::delete_launch_profile),
        )
        .route(
            "/api/launch-profiles/{id}/default",
            post(launch_profiles::set_default_launch_profile),
        )
        .route(
            "/api/launch-profiles/preview",
            post(launch_profiles::preview_launch_profile_resolution),
        )
        .route(
            "/api/quick-commands",
            get(quick_commands::list_quick_commands),
        )
        .route(
            "/api/quick-commands",
            post(quick_commands::create_quick_command),
        )
        .route(
            "/api/quick-commands/project",
            get(quick_commands::list_project_quick_commands),
        )
        .route(
            "/api/quick-commands/project",
            put(quick_commands::save_project_quick_commands),
        )
        .route(
            "/api/quick-commands/workspace",
            get(quick_commands::list_workspace_quick_commands),
        )
        .route(
            "/api/quick-commands/workspace",
            put(quick_commands::save_workspace_quick_commands),
        )
        .route(
            "/api/quick-commands/{id}",
            put(quick_commands::update_quick_command),
        )
        .route(
            "/api/quick-commands/{id}",
            delete(quick_commands::delete_quick_command),
        )
        .route("/api/usage-stats", get(usage_stats::query_usage_stats))
        .route(
            "/api/usage-stats/activity",
            get(usage_stats::query_usage_activity),
        )
        .route(
            "/api/context-usage/{pty_session_id}",
            get(usage_stats::query_context_usage),
        )
        .route(
            "/api/session-cost/{pty_session_id}",
            get(usage_stats::query_session_cost),
        )
        .route(
            "/api/usage-stats/input",
            post(usage_stats::record_terminal_input),
        )
        .route(
            "/api/usage-stats/refresh",
            post(usage_stats::refresh_usage_stats),
        )
        .route(
            "/api/session-index",
            get(agent_sessions::list_session_index),
        )
        .route(
            "/api/session-index/refresh",
            post(agent_sessions::refresh_session_index),
        )
        .route(
            "/api/session-index/codex-rollout-exists",
            get(agent_sessions::check_codex_rollout_exists),
        )
        .route(
            "/api/agent-transcript",
            post(agent_sessions::read_agent_transcript),
        )
        .route("/api/memories/search", post(memory::search_memory))
        .route("/api/memories", get(memory::list_memories))
        .route("/api/memories", post(memory::store_memory))
        .route("/api/memories/stats", get(memory::get_memory_stats))
        .route(
            "/api/memories/session-context",
            post(memory::prepare_session_context),
        )
        .route(
            "/api/memories/format",
            post(memory::format_memory_for_injection),
        )
        .route("/api/memories/{id}", get(memory::get_memory))
        .route("/api/memories/{id}", patch(memory::update_memory))
        .route("/api/memories/{id}", delete(memory::delete_memory))
        .route("/api/plans", get(plans::list_plans))
        .route("/api/plans/{file_name}", get(plans::get_plan_content))
        .route("/api/plans/{file_name}", delete(plans::delete_plan))
        .route("/api/mcp/servers", get(mcp::list_mcp_servers))
        .route("/api/mcp/servers", put(mcp::upsert_mcp_server))
        .route("/api/mcp/servers", delete(mcp::remove_mcp_server))
        .route("/api/mcp/servers/{name}", get(mcp::get_mcp_server))
        .route("/api/mcp/legacy-servers", get(mcp::list_legacy_mcp_servers))
        .route(
            "/api/mcp/legacy-servers/import",
            post(mcp::import_legacy_mcp_servers),
        )
        .route("/api/shared-mcp/config", get(mcp::get_shared_mcp_config))
        .route(
            "/api/shared-mcp/config",
            patch(mcp::update_shared_mcp_global_config),
        )
        .route("/api/shared-mcp/status", get(mcp::get_shared_mcp_status))
        .route(
            "/api/shared-mcp/servers",
            put(mcp::upsert_shared_mcp_server),
        )
        .route(
            "/api/shared-mcp/agent-servers",
            get(mcp::list_agent_mcp_servers),
        )
        .route(
            "/api/shared-mcp/agent-servers/{name}/import",
            post(mcp::import_agent_mcp_server),
        )
        .route(
            "/api/shared-mcp/servers/import-from-claude",
            post(mcp::import_shared_mcp_from_claude),
        )
        .route(
            "/api/shared-mcp/servers/{name}",
            delete(mcp::remove_shared_mcp_server),
        )
        .route(
            "/api/shared-mcp/servers/{name}/start",
            post(mcp::start_shared_mcp_server),
        )
        .route(
            "/api/shared-mcp/servers/{name}/stop",
            post(mcp::stop_shared_mcp_server),
        )
        .route(
            "/api/shared-mcp/servers/{name}/restart",
            post(mcp::restart_shared_mcp_server),
        )
        .route(
            "/api/local-history/init",
            post(local_history::init_project_history),
        )
        .route(
            "/api/local-history/config",
            get(local_history::get_history_config),
        )
        .route(
            "/api/local-history/config",
            put(local_history::update_history_config),
        )
        .route(
            "/api/local-history/stop",
            post(local_history::stop_project_history),
        )
        .route(
            "/api/local-history/cleanup",
            post(local_history::cleanup_project_history),
        )
        .route(
            "/api/local-history/legacy-cache/cleanup",
            post(local_history::cleanup_legacy_project_cache),
        )
        .route(
            "/api/local-history/files/versions",
            get(local_history::list_file_versions),
        )
        .route(
            "/api/local-history/files/content",
            get(local_history::get_version_content),
        )
        .route(
            "/api/local-history/files/restore",
            post(local_history::restore_file_version),
        )
        .route(
            "/api/local-history/files/diff",
            get(local_history::get_version_diff),
        )
        .route(
            "/api/local-history/files/diff-between",
            get(local_history::get_versions_diff),
        )
        .route("/api/local-history/labels", put(local_history::put_label))
        .route("/api/local-history/labels", get(local_history::list_labels))
        .route(
            "/api/local-history/labels",
            delete(local_history::delete_label),
        )
        .route(
            "/api/local-history/labels/restore",
            post(local_history::restore_to_label),
        )
        .route(
            "/api/local-history/labels/auto",
            post(local_history::create_auto_label),
        )
        .route(
            "/api/local-history/directory-changes",
            get(local_history::list_directory_changes),
        )
        .route(
            "/api/local-history/recent-changes",
            get(local_history::get_recent_changes),
        )
        .route(
            "/api/local-history/deleted-files",
            get(local_history::list_deleted_files),
        )
        .route(
            "/api/local-history/compress",
            post(local_history::compress_history),
        )
        .route(
            "/api/local-history/current-branch",
            get(local_history::get_current_branch),
        )
        .route(
            "/api/local-history/file-branches",
            get(local_history::get_file_branches),
        )
        .route(
            "/api/local-history/file-versions-by-branch",
            get(local_history::list_file_versions_by_branch),
        )
        .route(
            "/api/local-history/worktree-recent-changes",
            get(local_history::list_worktree_recent_changes),
        )
        .route("/api/workspaces", get(resources::list_workspaces))
        .route("/api/workspaces", post(resources::create_workspace))
        .route(
            "/api/workspaces/reorder",
            post(resources::reorder_workspaces),
        )
        .route(
            "/api/workspace-scan",
            get(resources::scan_workspace_directory),
        )
        .route("/api/workspaces/{name}", get(resources::get_workspace))
        .route("/api/workspaces/{name}", put(resources::update_workspace))
        .route(
            "/api/workspaces/{name}",
            delete(resources::delete_workspace),
        )
        .route(
            "/api/workspaces/{name}/project-path-status",
            get(resources::check_workspace_project_paths),
        )
        .route(
            "/api/workspaces/{name}/rename",
            post(resources::rename_workspace),
        )
        .route(
            "/api/workspaces/{name}/alias",
            patch(resources::update_workspace_alias),
        )
        .route(
            "/api/workspaces/{name}/path",
            patch(resources::update_workspace_path),
        )
        .route(
            "/api/workspaces/{name}/archived",
            patch(resources::set_workspace_archived),
        )
        .route(
            "/api/workspaces/{name}/projects/{projectId}/archived",
            patch(resources::set_workspace_project_archived),
        )
        .route(
            "/api/workspaces/{name}/provider",
            patch(resources::update_workspace_provider),
        )
        .route(
            "/api/workspaces/{name}/provider-account",
            patch(resources::update_workspace_provider_account),
        )
        .route(
            "/api/workspaces/{name}/projects",
            post(resources::add_workspace_project),
        )
        .route(
            "/api/workspaces/{name}/ssh-projects",
            post(resources::add_workspace_ssh_project),
        )
        .route(
            "/api/workspaces/{name}/projects/{project_id}",
            delete(resources::remove_workspace_project),
        )
        .route(
            "/api/workspaces/{name}/projects/{project_id}/alias",
            patch(resources::update_workspace_project_alias),
        )
        .route(
            "/api/workspace-migrations/preview",
            post(resources::preview_workspace_migration),
        )
        .route(
            "/api/workspace-migrations/execute",
            post(resources::execute_workspace_migration),
        )
        .route(
            "/api/workspace-migrations/{workspace_name}/{snapshot_id}/rollback",
            post(resources::rollback_workspace_migration),
        )
        .route(
            "/api/project-migrations/preview",
            post(resources::preview_project_migration),
        )
        .route(
            "/api/project-migrations/execute",
            post(resources::execute_project_migration),
        )
        .route(
            "/api/project-migrations/{workspace_name}/{snapshot_id}/rollback",
            post(resources::rollback_project_migration),
        )
        .route("/api/projects", get(resources::list_projects))
        .route("/api/projects", post(resources::add_project))
        .route("/api/projects/{id}", get(resources::get_project))
        .route("/api/projects/{id}", delete(resources::remove_project))
        .route(
            "/api/projects/{id}/name",
            patch(resources::update_project_name),
        )
        .route(
            "/api/projects/{id}/alias",
            patch(resources::update_project_alias),
        )
        // 导出到手机（docs/112 §6）：仅设备令牌 + 一次性导出码
        .route("/api/providers/export", post(provider_export::redeem))
        .route("/api/providers", get(resources::list_providers))
        .route("/api/providers", post(resources::add_provider))
        .route(
            "/api/providers/default",
            get(resources::get_default_provider),
        )
        .route(
            "/api/providers/default",
            post(resources::set_default_provider),
        )
        .route(
            "/api/providers/secret-status",
            get(resources::get_provider_secret_status),
        )
        .route(
            "/api/providers/{id}/env-preview",
            get(resources::preview_provider_env),
        )
        .route(
            "/api/providers/{id}/credentials",
            post(resources::resolve_provider_api_credentials),
        )
        .route(
            "/api/providers/{id}/login-accounts",
            get(resources::list_login_accounts),
        )
        .route(
            "/api/providers/{id}/login-accounts",
            post(resources::create_login_account),
        )
        .route(
            "/api/providers/{id}/accounts/{account_id}/login-status",
            get(resources::get_login_account_status),
        )
        .route(
            "/api/providers/{id}/accounts/{account_id}/login-command",
            get(resources::get_login_account_command),
        )
        .route(
            "/api/providers/{id}/accounts/{account_id}",
            delete(resources::delete_provider_account),
        )
        .route("/api/providers/{id}", get(resources::get_provider))
        .route("/api/providers/{id}", put(resources::update_provider))
        .route("/api/providers/{id}", delete(resources::remove_provider))
        .route("/api/settings", get(resources::get_settings))
        .route("/api/settings", put(resources::update_settings))
        .route(
            "/api/settings/web-access/password",
            post(resources::set_web_access_password),
        )
        .route("/api/fs/list", get(resources::fs_list_directory))
        .route("/api/fs/read", get(resources::fs_read_file))
        .route("/api/fs/search/files", get(resources::search_project_files))
        .route(
            "/api/fs/search/contents",
            get(resources::search_project_contents),
        )
        .route("/api/fs/raw", get(resources::fs_read_raw_file))
        .route("/api/fs/write", post(resources::fs_write_file))
        // 手机上传图片附件 → `<data_dir>/screenshots/`，返回路径供客户端粘进终端
        .route(
            "/api/attachments/image",
            post(attachments::upload_image).layer(axum::extract::DefaultBodyLimit::max(
                attachments::BODY_LIMIT,
            )),
        )
        .route(
            "/api/attachments/file",
            post(attachments::upload_file).layer(axum::extract::DefaultBodyLimit::max(
                attachments::FILE_BODY_LIMIT,
            )),
        )
        // 手机 ⇄ 电脑文件传输（docs/119）
        .route(
            "/api/transfers",
            get(transfers::list).post(transfers::create),
        )
        .route(
            "/api/transfers/upload",
            put(transfers::upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/api/transfers/{id}", delete(transfers::remove))
        .route("/api/transfers/{id}/content", get(transfers::content))
        .route("/api/transfers/{id}/ack", post(transfers::ack))
        .route("/api/fs/create-file", post(resources::fs_create_file))
        .route(
            "/api/fs/create-directory",
            post(resources::fs_create_directory),
        )
        .route("/api/fs/delete", post(resources::fs_delete_entry))
        .route("/api/fs/rename", post(resources::fs_rename_entry))
        .route("/api/fs/copy", post(resources::fs_copy_entry))
        .route("/api/fs/move", post(resources::fs_move_entry))
        .route("/api/fs/info", get(resources::fs_get_entry_info))
        .route("/api/todos", post(workflow::create_todo))
        .route("/api/todos/query", post(workflow::query_todos))
        .route("/api/todos/reorder", post(workflow::reorder_todos))
        .route(
            "/api/todos/batch-status",
            post(workflow::batch_update_todo_status),
        )
        .route("/api/todos/stats", get(workflow::get_todo_stats))
        .route("/api/todos/reminders", get(workflow::check_todo_reminders))
        .route(
            "/api/todos/{id}/activities",
            get(workflow::list_todo_activities),
        )
        .route("/api/todos/{id}", get(workflow::get_todo))
        .route("/api/todos/{id}", patch(workflow::update_todo))
        .route("/api/todos/{id}", delete(workflow::delete_todo))
        .route(
            "/api/todos/{id}/toggle-my-day",
            post(workflow::toggle_todo_my_day),
        )
        .route("/api/todos/{id}/subtasks", post(workflow::add_todo_subtask))
        .route(
            "/api/todo-subtasks/reorder",
            post(workflow::reorder_todo_subtasks),
        )
        .route(
            "/api/todo-subtasks/{id}",
            patch(workflow::update_todo_subtask),
        )
        .route(
            "/api/todo-subtasks/{id}",
            delete(workflow::delete_todo_subtask),
        )
        .route(
            "/api/todo-subtasks/{id}/toggle",
            post(workflow::toggle_todo_subtask),
        )
        .route("/api/specs", post(workflow::create_spec))
        .route("/api/specs", get(workflow::list_specs))
        .route(
            "/api/specs/{spec_id}/content",
            get(workflow::get_spec_content),
        )
        .route(
            "/api/specs/{spec_id}/content",
            put(workflow::save_spec_content),
        )
        .route("/api/specs/{spec_id}", patch(workflow::update_spec))
        .route("/api/specs/{spec_id}", delete(workflow::delete_spec))
        .route(
            "/api/specs/{spec_id}/sync-tasks",
            post(workflow::sync_spec_tasks),
        )
        .route("/api/task-bindings", post(workflow::create_task_binding))
        .route(
            "/api/task-bindings/query",
            post(workflow::query_task_bindings),
        )
        .route(
            "/api/task-bindings/by-session",
            get(workflow::find_task_binding_by_session),
        )
        .route("/api/task-bindings/{id}", get(workflow::get_task_binding))
        .route(
            "/api/task-bindings/{id}",
            patch(workflow::update_task_binding),
        )
        .route(
            "/api/task-bindings/{id}/merge-patch",
            patch(workflow::update_task_binding_patch),
        )
        .route(
            "/api/task-bindings/{id}",
            delete(workflow::delete_task_binding),
        )
        .route(
            "/api/task-bindings/{id}/cascade",
            delete(workflow::delete_task_binding_cascade),
        )
        .route(
            "/api/plan-collaboration/leader",
            post(workflow::register_plan_leader),
        )
        .route(
            "/api/plan-collaboration/worker",
            post(workflow::register_plan_worker),
        )
        .route(
            "/api/plan-collaboration/child",
            post(workflow::register_plan_child),
        )
        .route(
            "/api/plan-collaboration",
            get(workflow::get_plan_collaboration),
        )
        .route(
            "/api/plan-collaboration/reconcile",
            post(workflow::reconcile_plan_collaboration),
        );

    // ACP 移动桥（docs/112 §3）：鉴权与只读守卫同其他 /api/*，之后原样转给桌面 app。
    // Claude → Codex 上下文接续（摘要在 cc-panes-core，建会话 / 首条消息经 orchestrator）。
    let api = api
        .route(
            "/api/acp/handoff",
            post(acp_handoff::handoff)
                .layer(axum::extract::DefaultBodyLimit::max(acp::ACP_BODY_LIMIT)),
        )
        .route(
            "/api/acp/{*rest}",
            any(acp::proxy_rest).layer(axum::extract::DefaultBodyLimit::max(acp::ACP_BODY_LIMIT)),
        );
    // Bot 组网（docs/112 §5）：同上，原样转给桌面 app 的 /mesh/*。
    let api = api
        .route("/api/bots", get(mesh::bots_root))
        .route("/api/bots/{*rest}", any(mesh::bots_rest))
        .route("/api/contacts", get(mesh::contacts_root))
        .route("/api/contacts/{*rest}", any(mesh::contacts_rest));
    // 定时任务（docs/95）：同上，原样转给桌面 app 的 /automations/*（无删除路由，只能停用）。
    let api = api
        .route(
            "/api/automations",
            get(automations::root).post(automations::root),
        )
        .route("/api/automations/{*rest}", any(automations::rest));
    // 标签定时任务（docs/127）：直接读写 data.db，桌面的调度循环会看到。
    let api = api
        .route(
            "/api/tab-schedules",
            get(tab_schedules::list).post(tab_schedules::create),
        )
        .route("/api/tab-schedules/preview", post(tab_schedules::preview))
        .route(
            "/api/tab-schedules/{id}",
            put(tab_schedules::update).delete(tab_schedules::remove),
        )
        .route(
            "/api/tab-schedules/{id}/enabled",
            post(tab_schedules::set_enabled),
        )
        .route("/api/tab-schedules/{id}/run", post(tab_schedules::run_now))
        .route("/api/tab-schedules/{id}/runs", get(tab_schedules::runs));
    let api = api
        .route("/api/workflow-approvals", get(workflow_approvals::list))
        .route(
            "/api/workflow-approvals/approve",
            post(workflow_approvals::approve)
                .layer(axum::extract::DefaultBodyLimit::max(16 * 1024)),
        );
    let ws = Router::new()
        .route("/ws/{session_id}", get(ws_upgrade))
        .route("/ws/acp/{chat_id}", get(acp::ws_upgrade));
    // 免鉴权的存活探针：远程部署等待服务起来、设备视图区分"没在跑"和"令牌无效"。
    let auth = Router::new()
        .route(
            "/api/health",
            get(|State(state): State<AppState>| async move {
                axum::Json(health_body(&crate::state::STORAGE_HEALTH, &state.db_access))
            }),
        )
        .route("/api/device/pair", post(device::pair_device))
        .route("/api/device/challenge", post(device::mesh_challenge))
        .route("/api/auth/status", get(crate::web_auth::status))
        .route("/api/auth/login", post(crate::web_auth::login))
        .route("/api/auth/logout", post(crate::web_auth::logout))
        // 写路由策略（docs/123 S2b）覆盖每一条注册路由，免鉴权的也不例外。
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::route_policy::guard,
        ));
    // 层序：route_layer 后添加者更外层、先执行——access_control 必须先跑
    // （写入 RequestOrigin extension），read_only_guard 随后消费它。
    let protected = Router::new()
        .merge(api)
        .merge(ws)
        // 最内层：鉴权和只读会话守卫先跑，未鉴权的请求拿到的是 401 而不是 503。
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::route_policy::guard,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::web_auth::read_only_guard,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::web_auth::access_control,
        ));

    Router::new()
        .merge(auth)
        .merge(protected)
        .fallback(static_files::static_handler)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::browser_trust::guard,
        ))
        .layer(crate::compression::layer())
        .with_state(state)
}

#[cfg(test)]
mod health_body_tests;
