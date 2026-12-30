//! 业务服务：任务 / 编排、项目 / 工作空间、CLI / 技能 / 通知。

use super::foundation::{CoreServices, Repositories};
use crate::ccchan_service::CCChanService;
use crate::services::{
    self, ExternalSkillRegistry, FileSystemService, HistoryService, HistoryWatchManager,
    JournalService, LaunchHistoryService, LaunchProfileService, McpConfigService, McpMarketService,
    NotificationService, PiRpcService, PlanArchiveService, PlanService, ProjectCliHooksService,
    ProjectContextService, ProjectService, ProviderService, QuickCommandService, ScreenshotService,
    SessionIndexService, SkillLibraryService, SkillMarketService, SkillService, SpecService,
    TaskBindingService, TaskQueueService, TodoService, UninstallCleanupService, UsageStatsService,
    WorkspaceService, WorktreeService, WorktreeSetupService,
};
use std::sync::Arc;
use tracing::{info, warn};

/// 任务、编排、Agent 会话与用量。
pub(in crate::startup) struct TaskServices {
    pub(in crate::startup) launch_history_service: Arc<LaunchHistoryService>,
    pub(in crate::startup) provider_service: Arc<ProviderService>,
    pub(in crate::startup) channel_purity_service:
        Arc<services::channel_purity::ChannelPurityService>,
    pub(in crate::startup) todo_service: Arc<TodoService>,
    pub(in crate::startup) task_binding_service: Arc<TaskBindingService>,
    pub(in crate::startup) workflow_service: Arc<cc_panes_core::services::WorkflowService>,
    pub(in crate::startup) orchestration_lease_repo:
        Arc<cc_panes_core::repository::LeaseRepository>,
    pub(in crate::startup) task_verification_service: Arc<services::TaskVerificationService>,
    pub(in crate::startup) fork_review_service: Arc<services::ForkReviewService>,
    pub(in crate::startup) pi_rpc_service: Arc<PiRpcService>,
    pub(in crate::startup) acp_chat_service: Arc<services::AcpChatService>,
    pub(in crate::startup) bot_service: Arc<services::BotService>,
    pub(in crate::startup) mesh_peer_repo: Arc<cc_panes_core::repository::MeshPeerRepository>,
    pub(in crate::startup) task_queue_service: Arc<TaskQueueService>,
    pub(in crate::startup) plan_archive_service: Arc<PlanArchiveService>,
    pub(in crate::startup) usage_stats_service: Arc<UsageStatsService>,
}

pub(super) fn create_task_services(core: &CoreServices, repos: &Repositories) -> TaskServices {
    let CoreServices {
        settings_service,
        app_paths,
        db,
        ..
    } = core;
    let Repositories {
        history_repo,
        todo_repo,
        orchestration_writer,
        task_binding_repo,
        task_queue_repo,
        plan_repo,
        usage_stats_repo,
        ..
    } = repos;
    let launch_history_service = Arc::new(LaunchHistoryService::new(history_repo.clone()));
    // 主程序是 providers.json 的拥有者：旧数据迁移、密钥进系统钥匙串都在这里做。
    let provider_service = Arc::new(ProviderService::with_secret_store(
        app_paths.providers_path(),
        Arc::new(cc_panes_core::services::ProviderSecretStore::system()),
    ));
    let channel_purity_service = Arc::new(services::channel_purity::ChannelPurityService::new(
        app_paths.data_dir().to_path_buf(),
    ));
    let todo_service = Arc::new(TodoService::new(todo_repo.clone()));
    let task_binding_service = Arc::new(TaskBindingService::new(task_binding_repo.clone()));
    let workflow_service = Arc::new(cc_panes_core::services::WorkflowService::new(Arc::new(
        cc_panes_core::repository::WorkflowRepository::with_writer(
            db.clone(),
            orchestration_writer.clone(),
        ),
    )));
    // 编排宿主租约（docs/123 §5.2，S1）：编排 `start()` 经 LateServices 取用。
    let orchestration_lease_repo =
        Arc::new(cc_panes_core::repository::LeaseRepository::new(db.clone()));
    let task_verification_service = Arc::new(services::TaskVerificationService::new(
        app_paths.data_dir().to_path_buf(),
        task_binding_service.clone(),
    ));
    let fork_review_service = Arc::new(services::ForkReviewService::new(
        app_paths.data_dir().to_path_buf(),
    ));
    let pi_rpc_service = Arc::new(PiRpcService::new());
    let acp_chat_service = Arc::new(services::AcpChatService::new(
        app_paths.data_dir().join("agent-chats"),
    ));
    let bot_service = Arc::new(services::BotService::new(
        app_paths.data_dir().join("bots"),
        acp_chat_service.clone(),
        app_paths.clone(),
    ));
    let mesh_peer_repo = Arc::new(cc_panes_core::repository::MeshPeerRepository::new(
        db.clone(),
    ));
    let task_queue_service = Arc::new(TaskQueueService::new(
        task_queue_repo.clone(),
        app_paths.task_queue_images_dir(),
        ScreenshotService::screenshots_dir(),
    ));
    if let Err(error) = task_queue_service.set_global_enabled(
        settings_service.get_settings().terminal.task_queue_enabled,
        chrono::Utc::now().timestamp_millis(),
    ) {
        warn!(error = %error, "failed to initialize task queue runtime setting");
    }
    if let Err(error) = task_queue_service.prune_unreferenced_images() {
        warn!(error = %error, "failed to prune unreferenced task queue images");
    }
    let plan_archive_service = Arc::new(PlanArchiveService::new(plan_repo.clone()));
    let usage_stats_service = Arc::new(UsageStatsService::new_with_provider_and_settings(
        usage_stats_repo.clone(),
        launch_history_service.clone(),
        provider_service.clone(),
        settings_service.clone(),
    ));
    usage_stats_service.set_data_dir(app_paths.data_dir().to_path_buf());
    TaskServices {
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
        mesh_peer_repo,
        task_queue_service,
        plan_archive_service,
        usage_stats_service,
    }
}

/// 项目、工作空间、本地历史与会话索引。
pub(in crate::startup) struct ProjectServices {
    pub(in crate::startup) spec_service: Arc<SpecService>,
    pub(in crate::startup) project_service: Arc<ProjectService>,
    pub(in crate::startup) history_service: Arc<HistoryService>,
    pub(in crate::startup) history_watch_manager: Arc<HistoryWatchManager>,
    pub(in crate::startup) project_context_service: Arc<ProjectContextService>,
    pub(in crate::startup) journal_service: Arc<JournalService>,
    pub(in crate::startup) worktree_service: Arc<WorktreeService>,
    pub(in crate::startup) worktree_setup_service: Arc<WorktreeSetupService>,
    pub(in crate::startup) workspace_service: Arc<WorkspaceService>,
    pub(in crate::startup) session_index_service: Arc<SessionIndexService>,
}

pub(super) fn create_project_services(
    core: &CoreServices,
    repos: &Repositories,
    tasks: &TaskServices,
) -> ProjectServices {
    let CoreServices {
        settings_service,
        app_paths,
        ..
    } = core;
    let Repositories {
        project_repo,
        spec_repo,
        session_index_repo,
        ..
    } = repos;
    let TaskServices {
        launch_history_service,
        provider_service,
        todo_service,
        ..
    } = tasks;
    let spec_service = Arc::new(SpecService::new(spec_repo.clone(), todo_service.clone()));
    let project_service = Arc::new(ProjectService::new(project_repo.clone()));
    let history_service = Arc::new(HistoryService::new());
    // 数据目录不是项目：默认工作空间 path 指向这里，不能给自己建 .ccpanes/history（docs/98）
    history_service.set_protected_roots(vec![app_paths.data_dir().to_path_buf()]);
    app_paths.cleanup_self_ccpanes_pollution();
    let history_watch_manager = Arc::new(HistoryWatchManager::new(history_service.clone()));
    history_watch_manager.set_enabled(settings_service.get_settings().local_history.enabled);
    let project_context_service = Arc::new(ProjectContextService::new());
    let journal_service = Arc::new(JournalService::new(app_paths.workspaces_dir()));
    let worktree_service = Arc::new(WorktreeService::new());
    let worktree_setup_service = Arc::new(WorktreeSetupService::new(
        app_paths.worktree_setup_approvals_path(),
    ));
    let workspace_service = Arc::new(WorkspaceService::new(app_paths.workspaces_dir()));
    match workspace_service.migrate_project_identities() {
        Ok(report) if report.workspaces_updated > 0 => info!(
            workspaces = report.workspaces_updated,
            updated = report.projects_updated,
            removed = report.duplicates_removed,
            backups = report.backups_created,
            projects_manifest = report.projects_manifest_regenerated,
            "[project-identity] workspace projects migrated"
        ),
        Ok(_) => {}
        Err(error) => warn!(
            "[project-identity] workspace project migration failed: {}",
            error
        ),
    }
    // 默认工作空间：缺失自动创建（锚点为应用数据目录下的 workspaces/default）
    match workspace_service.ensure_default_workspace() {
        Ok(Some(ws)) => info!("[workspace] default workspace ensured at {:?}", ws.path),
        Ok(None) => {}
        Err(e) => warn!("[workspace] ensure default workspace failed: {}", e),
    }
    // Agent Chat 专用工作空间：常驻、不可删除，作为新会话默认 cwd（workspaces/agent-chat）
    match workspace_service.ensure_agent_chat_workspace() {
        Ok(Some(ws)) => info!("[workspace] agent-chat workspace ensured at {:?}", ws.path),
        Ok(None) => {}
        Err(e) => warn!("[workspace] ensure agent-chat workspace failed: {}", e),
    }
    cc_panes_core::services::session_index_roots::register_learned_roots_source(
        &session_index_repo,
    );
    let session_index_service = Arc::new(SessionIndexService::new_with_settings(
        session_index_repo.clone(),
        launch_history_service.clone(),
        workspace_service.clone(),
        settings_service.clone(),
    ));
    session_index_service.set_provider_service(provider_service.clone());
    // 会话列表（Claude / Codex 历史）也扫各登录账号目录；按会话 id 查找时还看设置里的额外账号目录。
    cc_panes_core::services::login_account::register_account_root_source(provider_service);
    cc_panes_core::services::account_dirs::register_settings_source(settings_service);
    ProjectServices {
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
    }
}

/// CLI 注册表、启动档、技能与通知。
pub(in crate::startup) struct ToolServices {
    pub(in crate::startup) cli_registry: Arc<cc_cli_adapters::CliToolRegistry>,
    pub(in crate::startup) external_skill_registry: Arc<ExternalSkillRegistry>,
    pub(in crate::startup) launch_profile_service: Arc<LaunchProfileService>,
    pub(in crate::startup) quick_command_service: Arc<QuickCommandService>,
    pub(in crate::startup) turn_notify_registry: Arc<services::TurnNotifyRegistry>,
    pub(in crate::startup) notification_preferences:
        Arc<services::notification_preferences::NotificationPreferenceService>,
    pub(in crate::startup) notification_service: Arc<NotificationService>,
    pub(in crate::startup) ccchan_service: Arc<CCChanService>,
    pub(in crate::startup) mcp_config_service: Arc<McpConfigService>,
    pub(in crate::startup) skill_service: Arc<SkillService>,
    pub(in crate::startup) project_skill_service: Arc<cc_panes_core::services::ProjectSkillService>,
    pub(in crate::startup) workspace_skill_service:
        Arc<cc_panes_core::services::WorkspaceSkillService>,
    pub(in crate::startup) mcp_market_service: Arc<McpMarketService>,
    pub(in crate::startup) skill_library_service: Arc<SkillLibraryService>,
    pub(in crate::startup) skill_market_service: Arc<SkillMarketService>,
    pub(in crate::startup) plan_service: Arc<PlanService>,
    pub(in crate::startup) filesystem_service: Arc<FileSystemService>,
    pub(in crate::startup) project_cli_hooks_service: Arc<ProjectCliHooksService>,
    pub(in crate::startup) uninstall_cleanup_service: Arc<UninstallCleanupService>,
}

pub(super) fn create_tool_services(
    core: &CoreServices,
    projects: &ProjectServices,
) -> ToolServices {
    let CoreServices {
        settings_service,
        app_paths,
        ..
    } = core;
    let ProjectServices {
        workspace_service, ..
    } = projects;
    // Keep the desktop surface aligned with the shared adapter registry. This
    // also drives the CLI installation status rendered by the settings UI.
    let cli_registry = Arc::new(cc_cli_adapters::CliToolRegistry::with_builtin_adapters());
    let external_skill_registry = Arc::new(ExternalSkillRegistry::new(cli_registry.clone()));
    let launch_profile_service = Arc::new(LaunchProfileService::new_with_external_skill_registry(
        app_paths.launch_profiles_path(),
        external_skill_registry.clone(),
    ));
    let quick_command_service = Arc::new(QuickCommandService::new(app_paths.quick_commands_path()));
    // 「本轮已富通知」标记注册表：trigger_notification 打标，状态机 turn_end 兜底查标去重
    let turn_notify_registry = Arc::new(services::TurnNotifyRegistry::new());
    let notification_preferences = Arc::new(
        services::notification_preferences::NotificationPreferenceService::new(
            crate::utils::app_config_dir(),
        ),
    );
    let notification_service = Arc::new(NotificationService::new(turn_notify_registry.clone()));
    let ccchan_service = Arc::new(CCChanService::new(
        settings_service.clone(),
        app_paths.clone(),
    ));
    let mcp_config_service = Arc::new(McpConfigService::with_paths(app_paths.clone()));
    let skill_service = Arc::new(SkillService::new());
    let project_skill_service = Arc::new(cc_panes_core::services::ProjectSkillService::new());
    let workspace_skill_service = Arc::new(cc_panes_core::services::WorkspaceSkillService::new(
        app_paths.clone(),
    ));
    let mcp_market_service = Arc::new(McpMarketService::new(
        app_paths.data_dir().join("market").join("mcp-icons"),
    ));
    let skill_library_service = Arc::new(SkillLibraryService::new(
        app_paths,
        Some(launch_profile_service.clone()),
    ));
    let skill_market_service = Arc::new(SkillMarketService::new(
        app_paths.skills_dir(),
        app_paths.user_skills_dir(),
        skill_library_service.clone(),
    ));
    let plan_service = Arc::new(PlanService::new(
        app_paths.clone(),
        workspace_service.clone(),
    ));
    let filesystem_service = Arc::new(FileSystemService::new());
    let project_cli_hooks_service = Arc::new(ProjectCliHooksService::new(cli_registry.clone()));
    let uninstall_cleanup_service = Arc::new(
        UninstallCleanupService::new(cli_registry.clone())
            .with_data_dir(app_paths.data_dir().to_path_buf()),
    );
    ToolServices {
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
    }
}
