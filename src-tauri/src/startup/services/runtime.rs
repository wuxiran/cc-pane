//! 运行期服务：终端、设备、进程监控、共享 MCP 与编排。

use super::domain::{ProjectServices, TaskServices, ToolServices};
use super::foundation::{CoreServices, Repositories};
use crate::commands;
use crate::services::{
    self, DshService, LayoutSnapshotService, MemoryService, OrchestratorService,
    PortPreviewService, ProcessMonitorService, SessionRestoreService, SharedMcpService,
    SshCredentialService, SshFileService, SshMachineService, StartLocks, SystemStatsService,
    TerminalBackendState, TerminalService, WebAccessLifecycle,
};
use crate::startup::boot_log::BootLog;
use std::sync::Arc;
use tracing::{debug, error};

/// 终端、终端后端与记忆库。
pub(in crate::startup) struct TerminalServices {
    pub(in crate::startup) ssh_credential_service: Arc<SshCredentialService>,
    pub(in crate::startup) terminal_service: Arc<TerminalService>,
    pub(in crate::startup) keep_awake_service:
        Arc<cc_panes_core::services::keep_awake::KeepAwakeService>,
    pub(in crate::startup) terminal_backend_state: Arc<TerminalBackendState>,
    pub(in crate::startup) memory_service: Arc<MemoryService>,
}

pub(super) fn create_terminal_services(
    boot: &mut BootLog,
    core: &CoreServices,
    tasks: &TaskServices,
    projects: &ProjectServices,
    tools: &ToolServices,
) -> TerminalServices {
    let CoreServices {
        settings_service,
        settings,
        app_paths,
        storage_health,
        ..
    } = core;
    let TaskServices {
        provider_service,
        acp_chat_service,
        ..
    } = tasks;
    let ProjectServices {
        spec_service,
        workspace_service,
        ..
    } = projects;
    let ToolServices {
        cli_registry,
        launch_profile_service,
        project_cli_hooks_service,
        ..
    } = tools;
    let ssh_credential_service = Arc::new(SshCredentialService::new());
    let terminal_service = Arc::new(TerminalService::new(
        settings_service.clone(),
        provider_service.clone(),
        app_paths.clone(),
        cli_registry.clone(),
        project_cli_hooks_service.clone(),
        ssh_credential_service.clone(),
    ));
    // 注入 Spec 服务到 Terminal 服务（终端启动时自动注入 spec prompt）
    terminal_service.set_spec_service(spec_service.clone());
    terminal_service.set_launch_profile_service(launch_profile_service.clone());
    terminal_service.set_workspace_service(workspace_service.clone());
    // agent 工作时阻止系统空闲休眠（app 侧：ACP 对话 + 非 daemon 模式会话）。
    let keep_awake_service = services::keep_awake_runtime::start_app_keep_awake(
        settings_service.clone(),
        terminal_service.clone(),
        acp_chat_service.clone(),
    );
    let terminal_backend_state = Arc::new(TerminalBackendState::from_env_or_in_process(
        terminal_service.clone(),
        app_paths.as_ref(),
    ));

    let memory_db_path = app_paths.memory_db_path(settings.general.memory_db_path.as_deref());
    boot.mark(format_args!("memory db: {}", memory_db_path.display()));
    let memory_service = Arc::new(
        MemoryService::new(memory_db_path.clone()).unwrap_or_else(|e| {
            error!(
                "MemoryService init failed: {}, using IN-MEMORY fallback: memories will NOT be saved (path={})",
                e,
                memory_db_path.display()
            );
            storage_health.record_fallback(
                cc_panes_core::models::storage_health::StorageComponent::Memory,
                &memory_db_path,
                &e,
            );
            MemoryService::new_memory().expect("MemoryService fallback failed")
        }),
    );
    TerminalServices {
        ssh_credential_service,
        terminal_service,
        keep_awake_service,
        terminal_backend_state,
        memory_service,
    }
}

/// SSH、设备、工作台与文件传输。
pub(in crate::startup) struct DeviceServices {
    pub(in crate::startup) github_cli_service: Arc<cc_panes_core::services::GithubCliService>,
    pub(in crate::startup) ssh_machine_service: Arc<SshMachineService>,
    pub(in crate::startup) ssh_file_service: Arc<SshFileService>,
    pub(in crate::startup) device_service: Arc<cc_panes_core::services::DeviceService>,
    pub(in crate::startup) device_directory: Arc<cc_panes_core::services::DeviceDirectory>,
    pub(in crate::startup) port_preview_service: Arc<PortPreviewService>,
    pub(in crate::startup) remote_session_router:
        Arc<cc_panes_core::services::remote_terminal::RemoteSessionRouter>,
    pub(in crate::startup) workbench_service: Arc<cc_panes_core::services::WorkbenchService>,
    pub(in crate::startup) tab_schedule_service: Arc<cc_panes_core::services::TabScheduleService>,
    pub(in crate::startup) device_token_service: Arc<cc_panes_core::services::DeviceTokenService>,
    pub(in crate::startup) transfer_service: Arc<cc_panes_core::services::TransferService>,
}

pub(super) fn create_device_services(
    core: &CoreServices,
    repos: &Repositories,
    tasks: &TaskServices,
    terminal: &TerminalServices,
) -> DeviceServices {
    let CoreServices { app_paths, db, .. } = core;
    let Repositories {
        session_index_repo, ..
    } = repos;
    let TaskServices {
        launch_history_service,
        task_binding_service,
        mesh_peer_repo,
        ..
    } = tasks;
    let TerminalServices {
        ssh_credential_service,
        terminal_service,
        terminal_backend_state,
        ..
    } = terminal;
    // GitHub 能力统一走本机 gh（复用用户登录，不存 token）。启动后台探测一次，只写日志。
    let github_cli_service = Arc::new(cc_panes_core::services::GithubCliService::system());
    {
        let github_cli_service = github_cli_service.clone();
        let _ = std::thread::Builder::new()
            .name("gh-probe".into())
            .spawn(move || {
                github_cli_service.probe();
            });
    }

    let ssh_machine_service = Arc::new(SshMachineService::with_connection_service(
        app_paths.data_dir().join("ssh-machines.json"),
        ssh_credential_service.clone(),
        terminal_service.ssh_connection_service(),
    ));
    let ssh_file_service = Arc::new(SshFileService::new(
        ssh_machine_service.clone(),
        terminal_service.ssh_connection_service(),
    ));
    let device_service = Arc::new(cc_panes_core::services::DeviceService::new(
        app_paths
            .data_dir()
            .join(cc_panes_core::services::device_service::DEVICES_FILE),
        Arc::new(cc_panes_core::services::KeyringDeviceTokenStore::default()),
        ssh_machine_service.clone(),
        terminal_service.ssh_connection_service(),
    ));
    let device_directory = Arc::new(cc_panes_core::services::DeviceDirectory::new(
        device_service.clone(),
        mesh_peer_repo.clone(),
    ));
    let port_preview_service = Arc::new(PortPreviewService::with_ssh(
        terminal_service.ssh_connection_service(),
    ));
    let remote_session_router = Arc::new(
        cc_panes_core::services::remote_terminal::RemoteSessionRouter::new(
            app_paths
                .data_dir()
                .join(cc_panes_core::services::remote_terminal::REMOTE_SESSIONS_FILE),
            device_directory.clone(),
        ),
    );
    terminal_backend_state.set_remote_router(remote_session_router.clone());
    // 工作台（docs/118）：会话上下文查 launch_history + TaskBinding，实时状态走终端后端
    // （daemon 模式下状态在 daemon 地址空间，必须经 backend 取，不能读本进程 TerminalService）。
    let tab_schedule_service = Arc::new(cc_panes_core::services::TabScheduleService::new(
        cc_panes_core::repository::TabScheduleRepository::new(db.clone()),
    ));
    let workbench_service = {
        let status_backend = terminal_backend_state.clone();
        let statuses: cc_panes_core::services::workbench::StatusSource =
            Arc::new(move || match status_backend.backend().get_all_status() {
                Ok(statuses) => statuses,
                Err(error) => {
                    debug!("[workbench] live status unavailable: {error}");
                    Vec::new()
                }
            });
        let env = Arc::new(cc_panes_core::services::StandardWorkbenchEnvironment::new(
            launch_history_service.clone(),
            task_binding_service.clone(),
            session_index_repo.clone(),
            statuses,
        ));
        Arc::new(cc_panes_core::services::WorkbenchService::new(
            cc_panes_core::repository::WorkbenchRepository::new(db.clone()),
            env,
        ))
    };
    // 与 cc-panes-web 进程共用同一份 device-tokens.json（配对码由本进程生成、由 web 兑换）。
    let device_token_service = Arc::new(cc_panes_core::services::DeviceTokenService::in_data_dir(
        app_paths.data_dir(),
    ));
    // 手机 ⇄ 电脑文件传输记录（docs/119）：与 cc-panes-web 进程共用 `<data>/transfers/`。
    let transfer_service = Arc::new(cc_panes_core::services::TransferService::in_data_dir(
        app_paths.data_dir(),
    ));
    DeviceServices {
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
    }
}

/// 进程监控、共享 MCP、编排与窗口状态。
pub(in crate::startup) struct RuntimeServices {
    pub(in crate::startup) process_monitor_service: Arc<ProcessMonitorService>,
    pub(in crate::startup) system_stats_service: Arc<SystemStatsService>,
    pub(in crate::startup) runner_service: Arc<cc_panes_core::services::RunnerService>,
    pub(in crate::startup) shared_mcp_service: Arc<SharedMcpService>,
    pub(in crate::startup) mcp_hub_service: Arc<cc_panes_core::services::McpHubService>,
    pub(in crate::startup) dsh_service: Arc<DshService>,
    pub(in crate::startup) session_restore_service: Arc<SessionRestoreService>,
    pub(in crate::startup) layout_snapshot_service: Arc<LayoutSnapshotService>,
    pub(in crate::startup) popup_data_store: commands::PopupDataStore,
    pub(in crate::startup) layout_switcher_snapshot_store: commands::LayoutSwitcherSnapshotStore,
    pub(in crate::startup) quick_terminal_session_store: commands::QuickTerminalSessionStore,
    pub(in crate::startup) orchestrator_service: Arc<OrchestratorService>,
    pub(in crate::startup) cursor_bridge_hub: Arc<cc_panes_core::services::CursorBridgeHub>,
    pub(in crate::startup) wallpaper_service: Arc<cc_panes_core::services::WallpaperService>,
    pub(in crate::startup) start_locks: Arc<StartLocks>,
    pub(in crate::startup) web_access_lifecycle: Arc<WebAccessLifecycle>,
}

pub(super) fn create_runtime_services(boot: &mut BootLog, core: &CoreServices) -> RuntimeServices {
    let CoreServices { app_paths, db, .. } = core;
    let process_monitor_service = Arc::new(ProcessMonitorService::new());
    let system_stats_service = Arc::new(SystemStatsService::new());

    let runner_repository = Arc::new(cc_panes_core::repository::RunnerRepository::new(db.clone()));
    let runner_service = Arc::new(cc_panes_core::services::RunnerService::new(
        runner_repository,
        process_monitor_service.clone(),
    ));

    let shared_mcp_service = Arc::new(SharedMcpService::new(app_paths));
    let mcp_hub_service = Arc::new(cc_panes_core::services::McpHubService::new(
        shared_mcp_service.clone(),
    ));
    let dsh_service = Arc::new(DshService::new(app_paths));
    dsh_service.start_background_sync();

    let session_restore_service =
        Arc::new(SessionRestoreService::new(db.clone(), app_paths.clone()));
    let layout_snapshot_service = Arc::new(LayoutSnapshotService::new(db.clone()));

    let popup_data_store = commands::PopupDataStore::default();
    let layout_switcher_snapshot_store = commands::LayoutSwitcherSnapshotStore::default();
    // F1.4：快捷终端当前会话 id（docs/105）。快捷终端的 tab 不在任何布局里，
    // 主窗口靠这条登记把它接进通知定位与「在主窗口打开」接管。
    let quick_terminal_session_store = commands::QuickTerminalSessionStore::default();
    let orchestrator_service = Arc::new(OrchestratorService::new(app_paths.as_ref()));
    // 登记簿按工作空间分目录，每个工作空间一个实例；MCP cursor_bridge 与 resume_binding
    // 都经同一个 hub 取实例，才能共用一把锁
    let cursor_bridge_hub = Arc::new(cc_panes_core::services::CursorBridgeHub::new(
        app_paths.clone(),
    ));
    let wallpaper_service = Arc::new(cc_panes_core::services::WallpaperService::new(
        app_paths.wallpapers_dir(),
    ));
    let start_locks = Arc::new(StartLocks::default());
    let web_access_lifecycle = Arc::new(WebAccessLifecycle::default());
    boot.mark("all services created");
    RuntimeServices {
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
    }
}
