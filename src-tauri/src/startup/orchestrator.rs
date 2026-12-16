//! 桌面编排宿主：本进程监听或与 daemon 协调，以及依赖状态机的队列、IM 与组网。

use crate::ccchan_service::CCChanService;
use crate::services::{
    self, DshService, ExternalSkillRegistry, HistoryWatchManager, LaunchHistoryService,
    LaunchProfileService, McpConfigService, MemoryService, NotificationService,
    OrchestratorService, PlanArchiveService, ProjectService, ProviderService,
    SessionRestoreService, SettingsService, SharedMcpService, SkillService, SpecService,
    SshMachineService, StartLocks, TaskBindingService, TaskQueueService, TaskQueueWorker,
    TerminalBackendState, TerminalDaemonControlLink, TerminalService, TodoService,
    WorkspaceService,
};
use crate::utils::AppPaths;
use crate::{commands, emitter};
use std::sync::Arc;
use tauri::Manager;
use tracing::{error, info};

/// `OrchestratorService::start` 与 `ui_provider_state` 的输入：从 Tauri 托管状态里取服务。
fn orchestrator_state_inputs(
    app: &tauri::AppHandle,
) -> services::orchestrator_service::OrchestratorStateInputs {
    fn shared<T: Send + Sync + 'static>(app: &tauri::AppHandle) -> Arc<T> {
        app.state::<Arc<T>>().inner().clone()
    }
    services::orchestrator_service::OrchestratorStateInputs {
        local_terminal_service: shared::<TerminalService>(app),
        terminal_backend: shared::<TerminalBackendState>(app),
        session_restore_service: shared::<SessionRestoreService>(app),
        provider_service: shared::<ProviderService>(app),
        launch_profile_service: shared::<LaunchProfileService>(app),
        shared_mcp_service: shared::<SharedMcpService>(app),
        mcp_config_service: shared::<McpConfigService>(app),
        project_service: shared::<ProjectService>(app),
        workspace_service: shared::<WorkspaceService>(app),
        ssh_machine_service: shared::<SshMachineService>(app),
        todo_service: shared::<TodoService>(app),
        memory_service: shared::<MemoryService>(app),
        task_binding_service: shared::<TaskBindingService>(app),
        task_queue_service: shared::<TaskQueueService>(app),
        spec_service: shared::<SpecService>(app),
        skill_service: shared::<SkillService>(app),
        external_skill_registry: shared::<ExternalSkillRegistry>(app),
        launch_history_service: shared::<LaunchHistoryService>(app),
        history_watch_manager: shared::<HistoryWatchManager>(app),
        notification_service: shared::<NotificationService>(app),
        ccchan_service: shared::<CCChanService>(app),
        settings_service: shared::<SettingsService>(app),
        plan_archive_service: shared::<PlanArchiveService>(app),
        runner_service: shared::<cc_panes_core::services::RunnerService>(app),
        dsh_service: shared::<DshService>(app),
        ai_panel_repo: shared::<cc_panes_core::repository::AiPanelRepository>(app),
        mcp_tool_call_stats_repo: shared::<cc_panes_core::repository::McpToolCallStatsRepository>(
            app,
        ),
        turn_notify_registry: shared::<services::TurnNotifyRegistry>(app),
        start_locks: shared::<StartLocks>(app),
        app_handle: app.clone(),
        app_paths: shared::<AppPaths>(app),
    }
}

/// 起桌面编排监听（`OrchestratorService::start`）。默认 `desktop` 模式在 setup 里直接调；
/// `orchestrator.host = auto` 时由宿主协调线程在桌面拿到租约后调（route B S8a）。
fn start_desktop_orchestrator(app: &tauri::AppHandle) {
    let orch_svc = app.state::<Arc<OrchestratorService>>();
    if let Err(e) = orch_svc.start(orchestrator_state_inputs(app)) {
        error!("[orchestrator] Failed to start: {}", e);
    }
}

/// daemon 当宿主时，桌面执行 daemon 经 control WS 转发来的「桌面执行」工具（docs/123
/// §8.4.4 D1，S8b-3a）：装上真实的 UI 工具分发，替换 `UnwiredUiToolDispatcher`。只在
/// `orchestrator.host != desktop` 时调（与 S7 UI 提供者同一个开关）。「UI 提供者
/// `AppState`」在第一次真有转发调用时才构造（`ui_provider_state`：不绑端口、不装 listener）。
fn install_forwarded_tool_dispatcher(app: &tauri::AppHandle) {
    let link = app.state::<Arc<TerminalDaemonControlLink>>();
    let app = app.clone();
    let dispatcher = services::orchestrator_service::ForwardedToolDispatcher::lazy(move || {
        app.state::<Arc<OrchestratorService>>()
            .ui_provider_state(&orchestrator_state_inputs(&app))
    });
    link.ui_dispatcher.install(Arc::new(dispatcher));
}

/// `orchestrator.host = auto`：daemon 可能是编排宿主。起协调线程，租约空出来（且 daemon
/// 不会接）时桌面再申请租约、采纳 manifest token、起编排监听（docs/123 §3.4）。
fn coordinate_orchestrator_host(app: &tauri::AppHandle) {
    use services::orchestrator_service::host_coordinator;
    let orch_svc = app.state::<Arc<OrchestratorService>>().inner().clone();
    let repo = (*app
        .state::<Arc<cc_panes_core::repository::LeaseRepository>>()
        .inner()
        .clone())
    .clone();
    let backend = app.state::<Arc<TerminalBackendState>>().inner().clone();
    let data_dir = app.state::<Arc<AppPaths>>().data_dir().to_path_buf();
    let world = host_coordinator::DesktopWorld {
        lease: Arc::new(cc_panes_core::services::LeaseService::new(
            repo.clone(),
            orch_svc.host_lease_owner(),
        )),
        repo,
        daemon_status: Box::new(move || {
            backend
                .daemon_client()
                .map(|client| client.status().map_err(|error| error.to_string()))
        }),
    };
    let lease = world.lease.clone();
    let starter = {
        let app = app.clone();
        let orch_svc = orch_svc.clone();
        move |fence| {
            let term = host_coordinator::DesktopHostTerm::acquired(lease, fence);
            let write_fence = term.fence.clone();
            // 与 shutdown() 互斥：关停之后不会再起。
            orch_svc.start_host_term(term, || {
                if let Err(error) = app
                    .state::<Arc<TaskBindingService>>()
                    .writer()
                    .install(write_fence)
                {
                    error!(%error, "cannot install orchestration writer for this term");
                    return;
                }
                orch_svc.adopt_manifest_token(&data_dir);
                start_desktop_orchestrator(&app);
            })
        }
    };
    info!("[orchestrator] orchestrator.host = auto: coordinating the host role with the daemon");
    // 句柄先登记、线程后起：关停与协调器启动之间没有空档。
    let (handle, cancelled) = host_coordinator::channel();
    if !orch_svc.register_host_coordinator(handle) {
        info!("[orchestrator] shutting down; host coordinator not started");
        return;
    }
    if let Err(error) = host_coordinator::spawn(cancelled, Box::new(world), Box::new(starter)) {
        // fail closed：没有协调器就不知道租约归谁，不起编排监听（daemon 或下次启动接手）。
        error!("[orchestrator] host coordinator could not start ({error}); not starting the orchestrator listener");
    }
}

/// 启动 Orchestrator HTTP 服务器
pub(super) fn start_orchestration(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let orch_svc = app.state::<Arc<OrchestratorService>>();
    let term_svc = app.state::<Arc<TerminalService>>();
    let terminal_backend_state = app.state::<Arc<TerminalBackendState>>();
    let tb_svc = app.state::<Arc<TaskBindingService>>();
    let lh_svc = app.state::<Arc<LaunchHistoryService>>();
    let settings_svc = app.state::<Arc<SettingsService>>();
    let turn_notify_registry_state = app.state::<Arc<services::TurnNotifyRegistry>>();
    // route B S8a：默认 `desktop` 照旧立即起；`auto` 先看租约（daemon 可能是宿主）。
    if settings_svc.get_settings().orchestrator.desktop_is_host() {
        start_desktop_orchestrator(app.handle());
    } else {
        // S8b-3a：daemon 当宿主时执行它转发来的「桌面执行」工具（默认 `desktop` 不装）。
        install_forwarded_tool_dispatcher(app.handle());
        coordinate_orchestrator_host(app.handle());
    }
    // 注入 Orchestrator 连接信息到 TerminalService
    if let Some(port) = orch_svc.port() {
        term_svc.set_orchestrator_info(port, orch_svc.token().to_string());
    }
    // 阶段 2.8：注入 SessionStateMachine 到 TerminalService（hook 主导时降级 PTY 推断）
    term_svc.set_state_machine(orch_svc.session_state_machine());

    let queue_worker = TaskQueueWorker::start(
        app.handle().clone(),
        app.state::<Arc<TaskQueueService>>().inner().clone(),
        terminal_backend_state.inner().clone(),
        orch_svc.session_state_machine(),
        lh_svc.inner().clone(),
        app.state::<Arc<cc_cli_adapters::CliToolRegistry>>()
            .inner()
            .clone(),
    )?;
    app.manage(queue_worker);

    // IM 外推桥：订阅状态机 broadcast，把会话事件推送到钉钉/企微/飞书。
    // Native focus is read only on the desktop. The daemon consumes transitions
    // only when an elected host has no connected desktop.
    let focus_app = app.handle().clone();
    let im_runtime = tauri::async_runtime::handle().inner().clone();
    let im_bridge = Arc::new(services::im_bridge::ImBridgeService::new(
        Arc::new(emitter::TauriEmitter::new(app.handle().clone())),
        Arc::new(move || {
            focus_app
                .get_webview_window("main")
                .and_then(|window| window.is_focused().ok())
                .unwrap_or(false)
        }),
        Arc::new(|| true),
        im_runtime,
        settings_svc.inner().clone(),
        tb_svc.inner().clone(),
    ));
    app.manage(im_bridge.clone());
    let im_inbound_status = im_bridge.inbound_status();
    services::im_bridge::spawn_im_transition_consumer(
        im_bridge,
        turn_notify_registry_state.inner().clone(),
        orch_svc.session_state_machine().subscribe_transitions(),
    );
    // Bot 组网（docs/112 §5）：服务按需工作；启动时只对齐一次 mDNS 广播。
    {
        let mesh = Arc::new(services::BotMeshService::new(
            app.handle().clone(),
            app.state::<Arc<services::BotService>>().inner().clone(),
            app.state::<Arc<services::AcpChatService>>().inner().clone(),
            app.state::<Arc<cc_panes_core::services::DeviceDirectory>>()
                .inner()
                .clone(),
            app.state::<Arc<cc_panes_core::services::DeviceTokenService>>()
                .inner()
                .clone(),
            settings_svc.inner().clone(),
        ));
        app.manage(mesh.clone());
        // 移动桥事件环：Web 访问没开时不记录（没有读者）。
        commands::sync_acp_event_log(app.handle());
        tauri::async_runtime::spawn_blocking(move || mesh.sync_advertisement());
    }
    // IM 入站（批次2）：Telegram 长轮询，把消息交给 Bot 联系人。
    services::im_bridge::spawn_im_inbound(
        Arc::new(services::bot_service::runtime(app.handle())),
        Arc::new(|| true),
        settings_svc.inner().clone(),
        app.state::<Arc<services::BotService>>().inner().clone(),
        app.state::<Arc<services::AcpChatService>>().inner().clone(),
        app.state::<Arc<AppPaths>>().data_dir().join("im-inbound"),
        im_inbound_status,
    );
    Ok(())
}
