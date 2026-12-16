//! 应用退出：保存终端输出、停掉子进程与后台服务。

use super::services::AppServices;
use crate::services::{
    self, HistoryService, OrchestratorService, PiRpcService, SessionRestoreService,
    SharedMcpService, TaskQueueWorker, TerminalService, UsageStatsService, WebAccessLifecycle,
    WorkspaceService,
};
use crate::webview_reliability;
use std::sync::Arc;
use tauri::Manager;
use tracing::{error, info};

/// 保存引用用于退出时清理
pub(crate) struct ExitCleanup {
    terminal_cleanup: Arc<TerminalService>,
    history_cleanup: Arc<HistoryService>,
    workspace_cleanup: Arc<WorkspaceService>,
    shared_mcp_cleanup: Arc<SharedMcpService>,
    session_restore_cleanup: Arc<SessionRestoreService>,
    usage_stats_cleanup: Arc<UsageStatsService>,
    web_access_cleanup: Arc<WebAccessLifecycle>,
    orchestrator_cleanup: Arc<OrchestratorService>,
    pi_rpc_cleanup: Arc<PiRpcService>,
    acp_chat_cleanup: Arc<services::AcpChatService>,
}

impl ExitCleanup {
    pub(crate) fn new(services: &AppServices) -> Self {
        Self {
            terminal_cleanup: services.terminal.terminal_service.clone(),
            history_cleanup: services.projects.history_service.clone(),
            workspace_cleanup: services.projects.workspace_service.clone(),
            shared_mcp_cleanup: services.runtime.shared_mcp_service.clone(),
            session_restore_cleanup: services.runtime.session_restore_service.clone(),
            usage_stats_cleanup: services.tasks.usage_stats_service.clone(),
            web_access_cleanup: services.runtime.web_access_lifecycle.clone(),
            orchestrator_cleanup: services.runtime.orchestrator_service.clone(),
            pi_rpc_cleanup: services.tasks.pi_rpc_service.clone(),
            acp_chat_cleanup: services.tasks.acp_chat_service.clone(),
        }
    }

    pub(crate) fn handle_run_event(&self, app_handle: &tauri::AppHandle, event: tauri::RunEvent) {
        let Self {
            terminal_cleanup,
            history_cleanup,
            workspace_cleanup,
            shared_mcp_cleanup,
            session_restore_cleanup,
            usage_stats_cleanup,
            web_access_cleanup,
            orchestrator_cleanup,
            pi_rpc_cleanup,
            acp_chat_cleanup,
        } = self;
        // 注：macOS 的 RunEvent::Opened 已由 tauri-plugin-deep-link 转成 on_open_url（见 setup），
        // 这里不再手动处理，避免重复分发同一个导入链接。
        if let tauri::RunEvent::ExitRequested { api, .. } = &event {
            if webview_reliability::webview_recovery_holds_exit() {
                info!("[webview-recovery] holding app open while main window rebuilds");
                api.prevent_exit();
            }
        }
        if let tauri::RunEvent::Exit = event {
            if let Some(recorder) =
                app_handle.try_state::<Arc<services::performance_recorder::PerformanceRecorder>>()
            {
                recorder.stop();
            }
            info!("[cleanup] Application exiting, cleaning up resources...");

            app_handle.state::<Arc<TaskQueueWorker>>().stop();

            // 在 cleanup_all() 前保存终端输出到文件
            let outputs = terminal_cleanup.get_all_session_outputs();
            if !outputs.is_empty() {
                info!(
                    "[cleanup] Saving {} session outputs for restore",
                    outputs.len()
                );
                for (session_id, lines) in &outputs {
                    if let Err(e) = session_restore_cleanup.save_session_output(session_id, lines) {
                        error!("[cleanup] Failed to save output for {}: {}", session_id, e);
                    }
                }
            }

            shared_mcp_cleanup.stop_health_check();
            shared_mcp_cleanup.stop_all();
            orchestrator_cleanup.shutdown();
            if let Err(e) = usage_stats_cleanup.flush_pending() {
                error!("[cleanup] Failed to flush usage stats: {}", e);
            }
            tauri::async_runtime::block_on(pi_rpc_cleanup.cleanup_all());
            tauri::async_runtime::block_on(acp_chat_cleanup.cleanup_all());
            terminal_cleanup.cleanup_all();
            history_cleanup.stop_all_watching();
            workspace_cleanup.stop_watcher();
            web_access_cleanup.shutdown_desktop();
        }
    }
}
