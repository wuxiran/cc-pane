//! 设置、主库与仓储。

use crate::commands;
use crate::repository::{
    Database, HistoryRepository, PlanRepository, ProjectRepository, SessionIndexRepository,
    SpecRepository, TaskBindingRepository, TaskQueueRepository, TodoRepository,
    UsageStatsRepository,
};
use crate::services::SettingsService;
use crate::startup::boot_log::BootLog;
use crate::utils::AppPaths;
use cc_panes_core::models::settings::AppSettings;
use std::sync::Arc;
use tracing::{error, info, warn};

/// 设置、日志级别、数据目录与主库：后面所有服务的前提。
pub(in crate::startup) struct CoreServices {
    pub(in crate::startup) settings_service: Arc<SettingsService>,
    pub(in crate::startup) settings: AppSettings,
    pub(in crate::startup) log_level: log::LevelFilter,
    pub(in crate::startup) app_paths: Arc<AppPaths>,
    pub(in crate::startup) storage_health:
        Arc<cc_panes_core::models::storage_health::StorageHealth>,
    pub(in crate::startup) db: Arc<Database>,
}

pub(super) fn create_core_services(boot: &mut BootLog) -> CoreServices {
    // 1. 先加载设置，取得 data_dir + log_level
    let settings_service = Arc::new(SettingsService::new());
    let settings = settings_service.get_settings();
    let data_dir = settings.general.data_dir.clone();
    let log_level = match settings.general.log_level.as_str() {
        "error" => log::LevelFilter::Error,
        "warn" => log::LevelFilter::Warn,
        "debug" => log::LevelFilter::Debug,
        "trace" => log::LevelFilter::Trace,
        _ => log::LevelFilter::Info,
    };

    boot.mark(format_args!("settings loaded (log_level={:?})", log_level));

    // 1.5 如果代理已启用，设置进程级环境变量（影响 updater 等 HTTP 请求）
    if settings.proxy.enabled && !settings.proxy.host.is_empty() {
        for (key, value) in settings.proxy.to_env_vars() {
            // SAFETY: 在 main 线程启动阶段调用，此时无其他线程读取这些变量
            unsafe {
                std::env::set_var(&key, &value);
            }
        }
    }

    // 2. 构造路径管理器
    let app_paths = Arc::new(AppPaths::new(data_dir));
    // 项目机器本地缓存（<data_dir>/project-cache/<key>）按本实例的数据目录解析。
    app_paths.install_as_process_data_dir();
    boot.mark("app_paths initialized");

    // 3. 各服务用 app_paths 初始化
    boot.mark("initializing database...");
    // 存储降级登记：主库/记忆库退回内存库时由前端常驻告警（退出即丢数据）。
    let storage_health = Arc::new(cc_panes_core::models::storage_health::StorageHealth::new());
    let db = match Database::new(app_paths.database_path()) {
        Ok(db) => Arc::new(db),
        Err(e) => {
            error!(
                "Database initialization failed: {}, falling back to IN-MEMORY database: NOTHING WILL BE SAVED (path={})",
                e,
                app_paths.database_path().display()
            );
            storage_health.record_fallback(
                cc_panes_core::models::storage_health::StorageComponent::Database,
                &app_paths.database_path(),
                &e,
            );
            Arc::new(Database::new_fallback().unwrap_or_else(|e2| {
                panic!(
                    "Database initialization completely failed (including fallback): {}",
                    e2
                );
            }))
        }
    };
    boot.mark("database initialized");
    CoreServices {
        settings_service,
        settings,
        log_level,
        app_paths,
        storage_health,
        db,
    }
}

/// SQLite 仓储，以及启动时就定下来的编排宿主模式。
pub(in crate::startup) struct Repositories {
    pub(in crate::startup) session_relocation_service:
        Arc<cc_panes_core::services::session_relocation::SessionRelocationService>,
    pub(in crate::startup) project_repo: Arc<ProjectRepository>,
    pub(in crate::startup) history_repo: Arc<HistoryRepository>,
    pub(in crate::startup) todo_repo: Arc<TodoRepository>,
    pub(in crate::startup) spec_repo: Arc<SpecRepository>,
    pub(in crate::startup) startup_host_mode: commands::StartupHostMode,
    pub(in crate::startup) orchestration_writer: cc_panes_core::repository::OrchestrationWriter,
    pub(in crate::startup) task_binding_repo: Arc<TaskBindingRepository>,
    pub(in crate::startup) task_queue_repo: Arc<TaskQueueRepository>,
    pub(in crate::startup) plan_repo: Arc<PlanRepository>,
    pub(in crate::startup) usage_stats_repo: Arc<UsageStatsRepository>,
    pub(in crate::startup) session_index_repo: Arc<SessionIndexRepository>,
    pub(in crate::startup) ai_panel_repo: Arc<cc_panes_core::repository::AiPanelRepository>,
    pub(in crate::startup) mcp_tool_call_stats_repo:
        Arc<cc_panes_core::repository::McpToolCallStatsRepository>,
    pub(in crate::startup) heavy_commands_repo:
        Arc<cc_panes_core::repository::HeavyCommandsRepository>,
}

pub(super) fn create_repositories(core: &CoreServices) -> Repositories {
    let CoreServices {
        settings,
        app_paths,
        db,
        ..
    } = core;
    let session_relocation_service = Arc::new(
        cc_panes_core::services::session_relocation::SessionRelocationService::new(
            app_paths,
            db.clone(),
        ),
    );
    let project_repo = Arc::new(ProjectRepository::new(db.clone()));
    match project_repo.migrate_project_identities() {
        Ok(report) if report.projects_updated > 0 || report.duplicates_removed > 0 => info!(
            updated = report.projects_updated,
            removed = report.duplicates_removed,
            "[project-identity] SQLite projects migrated"
        ),
        Ok(_) => {}
        Err(error) => warn!(
            "[project-identity] SQLite project migration failed: {}",
            error
        ),
    }
    let history_repo = Arc::new(HistoryRepository::new(db.clone()));
    let todo_repo = Arc::new(TodoRepository::new(db.clone()));
    let spec_repo = Arc::new(SpecRepository::new(db.clone()));
    // Host mode takes effect on restart only; every startup-time routing
    // decision reads this one capture instead of the live setting.
    let startup_host_mode = commands::StartupHostMode::capture(&settings.orchestrator);
    let orchestration_writer = if startup_host_mode.desktop_is_host() {
        cc_panes_core::repository::OrchestrationWriter::default()
    } else {
        cc_panes_core::repository::OrchestrationWriter::managed(app_paths.data_dir())
    };
    let task_binding_repo = Arc::new(TaskBindingRepository::with_writer(
        db.clone(),
        orchestration_writer.clone(),
    ));
    let task_queue_repo = Arc::new(TaskQueueRepository::new(db.clone()));
    let plan_repo = Arc::new(PlanRepository::new(db.clone()));
    let usage_stats_repo = Arc::new(UsageStatsRepository::new(db.clone()));
    let session_index_repo = Arc::new(SessionIndexRepository::new(db.clone()));
    let ai_panel_repo = Arc::new(cc_panes_core::repository::AiPanelRepository::new(
        db.clone(),
    ));
    let mcp_tool_call_stats_repo = Arc::new(
        cc_panes_core::repository::McpToolCallStatsRepository::new(db.clone()),
    );
    let heavy_commands_repo = Arc::new(cc_panes_core::repository::HeavyCommandsRepository::new(
        db.clone(),
    ));
    Repositories {
        session_relocation_service,
        project_repo,
        history_repo,
        todo_repo,
        spec_repo,
        startup_host_mode,
        orchestration_writer,
        task_binding_repo,
        task_queue_repo,
        plan_repo,
        usage_stats_repo,
        session_index_repo,
        ai_panel_repo,
        mcp_tool_call_stats_repo,
        heavy_commands_repo,
    }
}
