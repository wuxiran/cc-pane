//! 把服务登记为 Tauri 托管状态。

use super::domain::{ProjectServices, TaskServices, ToolServices};
use super::foundation::{CoreServices, Repositories};
use super::runtime::{DeviceServices, RuntimeServices, TerminalServices};
use super::AppServices;
use crate::commands;
use crate::services::{self, BrowserTabManager};
use std::sync::Arc;

pub(in crate::startup) fn manage_services(
    builder: tauri::Builder<tauri::Wry>,
    services: AppServices,
) -> tauri::Builder<tauri::Wry> {
    let AppServices {
        core,
        repos,
        tasks,
        projects,
        tools,
        terminal,
        devices,
        runtime,
    } = services;
    let CoreServices {
        settings_service,
        app_paths,
        storage_health,
        ..
    } = core;
    let Repositories {
        session_relocation_service,
        startup_host_mode,
        ai_panel_repo,
        mcp_tool_call_stats_repo,
        heavy_commands_repo,
        ..
    } = repos;
    let TaskServices {
        launch_history_service,
        provider_service,
        channel_purity_service,
        todo_service,
        task_binding_service,
        workflow_service,
        orchestration_lease_repo,
        task_verification_service,
        fork_review_service,
        pi_rpc_service,
        acp_chat_service,
        bot_service,
        task_queue_service,
        plan_archive_service,
        usage_stats_service,
        ..
    } = tasks;
    let ProjectServices {
        spec_service,
        project_service,
        history_service,
        history_watch_manager,
        project_context_service,
        journal_service,
        worktree_service,
        worktree_setup_service,
        workspace_service,
        session_index_service,
        ..
    } = projects;
    let ToolServices {
        cli_registry,
        external_skill_registry,
        launch_profile_service,
        quick_command_service,
        turn_notify_registry,
        notification_preferences,
        notification_service,
        ccchan_service,
        mcp_config_service,
        skill_service,
        project_skill_service,
        workspace_skill_service,
        mcp_market_service,
        skill_library_service,
        skill_market_service,
        plan_service,
        filesystem_service,
        project_cli_hooks_service,
        uninstall_cleanup_service,
        ..
    } = tools;
    let TerminalServices {
        terminal_service,
        keep_awake_service,
        terminal_backend_state,
        memory_service,
        ..
    } = terminal;
    let DeviceServices {
        github_cli_service,
        ssh_machine_service,
        ssh_file_service,
        device_service,
        device_directory,
        port_preview_service,
        remote_session_router,
        workbench_service,
        tab_schedule_service,
        device_token_service,
        transfer_service,
        ..
    } = devices;
    let RuntimeServices {
        process_monitor_service,
        system_stats_service,
        runner_service,
        shared_mcp_service,
        mcp_hub_service,
        dsh_service,
        session_restore_service,
        layout_snapshot_service,
        popup_data_store,
        layout_switcher_snapshot_store,
        quick_terminal_session_store,
        orchestrator_service,
        cursor_bridge_hub,
        wallpaper_service,
        start_locks,
        web_access_lifecycle,
        ..
    } = runtime;
    builder
        .manage(app_paths)
        .manage(storage_health)
        .manage(Arc::new(cc_panes_core::services::DiskCleanupService::new()))
        .manage(project_service)
        .manage(terminal_service)
        .manage(pi_rpc_service)
        .manage(acp_chat_service.checkpoint_service())
        .manage(acp_chat_service)
        .manage(commands::AcpSubscriptions::default())
        .manage(startup_host_mode)
        .manage(bot_service.clone())
        .manage(terminal_backend_state)
        .manage(keep_awake_service)
        .manage(Arc::new(services::TailscaleCredentialService::system()))
        .manage(launch_history_service)
        .manage(session_relocation_service)
        .manage(usage_stats_service)
        .manage(session_index_service)
        .manage(history_service)
        .manage(history_watch_manager)
        .manage(project_cli_hooks_service)
        .manage(uninstall_cleanup_service)
        .manage(project_context_service)
        .manage(journal_service)
        .manage(worktree_service)
        .manage(worktree_setup_service)
        .manage(port_preview_service)
        .manage(workspace_service)
        .manage(settings_service)
        .manage(Arc::new(
            cc_panes_core::services::ProviderExportService::new(provider_service.clone()),
        ))
        .manage(provider_service)
        .manage(Arc::new(cc_panes_core::services::MagpieLiveService::new()))
        .manage(channel_purity_service)
        .manage(launch_profile_service)
        .manage(quick_command_service)
        .manage(notification_preferences)
        .manage(notification_service)
        .manage(Arc::new(services::NotifyPopupService::new()))
        .manage(turn_notify_registry)
        .manage(ccchan_service)
        .manage(todo_service)
        .manage(task_binding_service)
        .manage(workbench_service)
        .manage(tab_schedule_service)
        .manage(workflow_service)
        .manage(orchestration_lease_repo)
        .manage(task_verification_service)
        .manage(fork_review_service)
        .manage(task_queue_service)
        .manage(ai_panel_repo)
        .manage(mcp_tool_call_stats_repo)
        .manage(heavy_commands_repo)
        .manage(spec_service)
        .manage(mcp_config_service)
        .manage(skill_service)
        .manage(project_skill_service)
        .manage(workspace_skill_service)
        .manage(mcp_market_service)
        .manage(skill_market_service)
        .manage(skill_library_service)
        .manage(external_skill_registry)
        .manage(plan_service)
        .manage(plan_archive_service)
        .manage(filesystem_service)
        .manage(memory_service)
        .manage(ssh_machine_service)
        .manage(github_cli_service)
        .manage(ssh_file_service)
        .manage(device_service)
        .manage(device_directory)
        .manage(remote_session_router)
        .manage(device_token_service)
        .manage(transfer_service)
        .manage(process_monitor_service)
        .manage(system_stats_service)
        .manage(runner_service)
        .manage(start_locks)
        .manage(web_access_lifecycle.clone())
        .manage(shared_mcp_service.clone())
        .manage(mcp_hub_service)
        .manage(dsh_service.clone())
        .manage(session_restore_service)
        .manage(layout_snapshot_service)
        .manage(popup_data_store)
        .manage(layout_switcher_snapshot_store)
        .manage(quick_terminal_session_store)
        .manage(orchestrator_service.clone())
        .manage(cursor_bridge_hub)
        .manage(wallpaper_service)
        .manage(Arc::new(BrowserTabManager::default()))
        .manage(cli_registry)
        .manage(crate::import::PendingImportStore::default())
}
