use std::sync::Arc;

use cc_cli_adapters::CliToolRegistry;
use cc_panes_core::services::{
    ExternalSkillRegistry, FileSystemService, HistoryService, JournalService, LaunchHistoryService,
    LaunchProfileService, LayoutSnapshotService, McpConfigService, MemoryService, PlanService,
    ProcessMonitorService, ProjectCliHooksService, ProjectService, ProviderService,
    QuickCommandService, RunnerService, SessionIndexService, SessionRestoreService,
    SettingsService, SharedMcpService, SkillService, SpecService, SshMachineService,
    TaskBindingService, TerminalBackend, TodoService, UsageStatsService, UserSkillService,
    WorkspaceService, WorktreeService,
};

use crate::web_auth::WebAuthStore;
use crate::ws_emitter::WsEmitter;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalOutputMode {
    Emitter,
    Polling,
}

/// 进程级存储降级登记（记忆库退回内存库时写入），由 `/api/health` 的
/// `storageDegraded` 字段对外暴露——公开探针只给布尔值，不泄露路径/错误文本。
pub static STORAGE_HEALTH: std::sync::LazyLock<
    cc_panes_core::models::storage_health::StorageHealth,
> = std::sync::LazyLock::new(cc_panes_core::models::storage_health::StorageHealth::new);

/// Shared application state for axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub terminal_backend: Arc<dyn TerminalBackend>,
    pub workspace_service: Arc<WorkspaceService>,
    pub project_service: Arc<ProjectService>,
    pub provider_service: Arc<ProviderService>,
    pub settings_service: Arc<SettingsService>,
    pub filesystem_service: Arc<FileSystemService>,
    pub todo_service: Arc<TodoService>,
    pub spec_service: Arc<SpecService>,
    pub task_binding_service: Arc<TaskBindingService>,
    pub task_verification_service: Arc<cc_panes_core::services::TaskVerificationService>,
    pub fork_review_service: Arc<cc_panes_core::services::ForkReviewService>,
    pub launch_history_service: Arc<LaunchHistoryService>,
    pub layout_snapshot_service: Arc<LayoutSnapshotService>,
    pub launch_profile_service: Arc<LaunchProfileService>,
    pub quick_command_service: Arc<QuickCommandService>,
    pub tab_schedule_service: Arc<cc_panes_core::services::TabScheduleService>,
    pub memory_service: Arc<MemoryService>,
    pub ssh_machine_service: Arc<SshMachineService>,
    pub session_restore_service: Arc<SessionRestoreService>,
    pub history_service: Arc<HistoryService>,
    pub worktree_service: Arc<WorktreeService>,
    pub runner_service: Arc<RunnerService>,
    pub process_monitor_service: Arc<ProcessMonitorService>,
    pub project_cli_hooks_service: Arc<ProjectCliHooksService>,
    pub journal_service: Arc<JournalService>,
    pub cli_registry: Arc<CliToolRegistry>,
    pub mcp_config_service: Arc<McpConfigService>,
    pub shared_mcp_service: Arc<SharedMcpService>,
    pub skill_service: Arc<SkillService>,
    pub plan_service: Arc<PlanService>,
    pub external_skill_registry: Arc<ExternalSkillRegistry>,
    pub user_skill_service: Arc<UserSkillService>,
    pub skill_library_service: Arc<cc_panes_core::services::SkillLibraryService>,
    pub usage_stats_service: Arc<UsageStatsService>,
    pub session_index_service: Arc<SessionIndexService>,
    pub ws_emitter: Arc<WsEmitter>,
    pub web_auth: Arc<WebAuthStore>,
    pub default_cwd: String,
    pub output_mode: TerminalOutputMode,
    /// ACP 移动桥的上游（桌面 app 内 orchestrator，docs/112 §3）。
    pub acp_host: Arc<crate::routes::acp::AcpHost>,
    /// data.db 写入门控（docs/123 S2b）。migrate 模式、测试为不受限。
    pub db_access: crate::db_access::DbAccess,
    /// 文件类路由拒绝数据目录下的 data.db 系列文件（docs/123 S10 前置）。测试默认不保护。
    pub data_db_guard: crate::data_db_guard::DataDbGuard,
}

#[cfg(test)]
pub fn test_session_index_service(workspaces_dir: std::path::PathBuf) -> Arc<SessionIndexService> {
    let db = Arc::new(
        cc_panes_core::repository::Database::new_fallback().expect("session index test database"),
    );
    Arc::new(SessionIndexService::new(
        Arc::new(cc_panes_core::repository::SessionIndexRepository::new(
            db.clone(),
        )),
        Arc::new(LaunchHistoryService::new(Arc::new(
            cc_panes_core::repository::HistoryRepository::new(db),
        ))),
        Arc::new(WorkspaceService::new(workspaces_dir)),
    ))
}

#[cfg(test)]
pub fn test_tab_schedule_service() -> Arc<cc_panes_core::services::TabScheduleService> {
    let db = Arc::new(
        cc_panes_core::repository::Database::new_fallback().expect("tab schedule test database"),
    );
    Arc::new(cc_panes_core::services::TabScheduleService::new(
        cc_panes_core::repository::TabScheduleRepository::new(db),
    ))
}
