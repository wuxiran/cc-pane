//! 任期工具面（docs/123 §8.4.1、§8.4.3 第 4 步，S8b-1）：daemon 当宿主的每个任期，在一个
//! **本任期专用**的 tokio runtime 上组装一份 `AppState`，用 crate 的 `build_router` 出路由。
//!
//! - 进程级的对象（终端、CLI 注册表、启动档、工作空间、设置 …）来自 [`HostSeed`]，由
//!   `main.rs` 构造一次、跨任期共用。
//! - data.db 上的服务全部建在本任期的 follower `Database`（[`HostDb`]）上（S8b-R 之后仓储都
//!   能在 follower 上跑）；进程内的表（`tasks`、pending 队列、delivery 锁、`ai_panels` …）与
//!   状态机**每个任期新建**，上一任期的在途状态不带进下一任期（§3.3）。
//! - 拆除：先停监听，再 [`TermSurface::shutdown`] 关掉整个 runtime——axum 的连接任务是
//!   `tokio::spawn` 出来的，只有关 runtime 才能把一直开着的 MCP 流一起收掉。宿主 runtime
//!   跨任期常驻，所以工具面不能跑在它上面。
//!
//! 默认 `desktop` 下这里一行都不会执行：只有 supervisor 进入任期才构造。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use cc_panes_core::events::EventEmitter;
use cc_panes_core::orchestration::report_delivery_cache::{FailedReportCache, SentReportCache};
use cc_panes_core::repository::{
    AiPanelRepository, HistoryRepository, McpToolCallStatsRepository, PlanRepository,
    ProjectRepository, RunnerRepository, SpecRepository, TaskBindingRepository,
    TaskQueueRepository, TodoRepository, WorkbenchRepository, WorkflowRepository,
};
use cc_panes_core::services::{
    CursorBridgeHub, DshService, ExternalSkillRegistry, GithubCliService, HistoryService,
    HistoryWatchManager, LaunchHistoryService, LaunchProfileService, McpConfigService,
    MemoryService, PipeEventService, PlanArchiveService, ProcessMonitorService, ProjectService,
    ProviderService, RunnerService, SessionRestoreService, SessionStateMachine, SettingsService,
    SharedMcpService, SkillService, SpecService, SshCredentialService, SshMachineService,
    TaskBindingService, TaskQueueService, TerminalBackend, TerminalService, TodoService,
    WorkbenchService, WorkflowService, WorkspaceService,
};
use cc_panes_core::utils::AppPaths;
use cc_panes_orchestrator::host_ports::HostExtensions;
use cc_panes_orchestrator::rest_rate_limit::RestRateLimiter;
use cc_panes_orchestrator::service::dispatch_retry::RetryGate;
use cc_panes_orchestrator::service::host_surface::HostSurface;
use cc_panes_orchestrator::service::ports::{Late, LateServices};
use cc_panes_orchestrator::service::transport_router::build_router;
use cc_panes_orchestrator::service::{AiPanelRegistry, AppState, StartLocks};
use cc_panes_orchestrator::token::OrchestratorToken;
use tokio::runtime::{Handle, Runtime};
use tracing::{info, warn};

use super::db::HostDb;
use super::gate::InflightGate;
use super::host_ports::{DaemonUi, UnavailableBrowserControl};
use super::policy::{DaemonSurfacePolicy, GateAdmission};

/// 任期 runtime 的拆除上限（同桌面 auto 任期的 `LOST_TERM_DRAIN`）。
pub const LOST_TERM_DRAIN: Duration = Duration::from_secs(2);

/// 任期 runtime 关掉之后，最多再等多久让还在跑的阻塞工作结束（Codex S8b-1 第二轮）。daemon
/// 上开放的阻塞工作正常是毫秒级；10 秒内没结束就当它卡住了（FIFO、挂住的网络盘、不带超时的
/// `wsl.exe`），本进程不再当宿主。加上 `LOST_TERM_DRAIN`，拆除最多 12 秒，小于租约 TTL（30 秒）。
pub const TERM_WORK_DEADLINE: Duration = Duration::from_secs(10);

/// 「跟随磁盘」的配置服务多久看一次文件（同 `LaunchProfileService` 的节流）。
const DISK_FOLLOW_INTERVAL: Duration = Duration::from_secs(1);

/// daemon 进程已经构造好的对象（§8.4.1 `HostSeed`）：跨任期共用。
#[derive(Clone)]
pub struct HostSeed {
    pub follow_background: bool,
    pub im_enabled: bool,
    pub bots_enabled: bool,
    pub bots: Arc<std::sync::OnceLock<Arc<cc_panes_core::services::BotMeshService>>>,
    pub automations_enabled: bool,
    pub acp_runtime: Handle,
    pub acp: Arc<std::sync::OnceLock<Arc<cc_panes_core::services::AcpChatService>>>,
    pub acp_enabled: bool,
    pub prepared_engines: bool,
    pub daemon: crate::server::DaemonConfig,
    pub control: Arc<crate::orchestrator_control::OrchestratorControl>,
    pub app_paths: Arc<AppPaths>,
    /// 与开关共用同一份：生产里开关每 2 秒重读 config.toml（`settings_host_mode`），当宿主期间
    /// 每个周期都会读开关，所以只读工具看到的设置最多晚 2 秒（K4）。
    pub settings: Arc<SettingsService>,
    pub terminal_service: Arc<TerminalService>,
    /// 本进程的 `InProcessTerminalBackend`。
    pub terminal_backend: Arc<dyn TerminalBackend>,
    pub provider_service: Arc<ProviderService>,
    /// 读路径按文件指纹热重载（跨进程安全）。
    pub launch_profile_service: Arc<LaunchProfileService>,
    pub external_skill_registry: Arc<ExternalSkillRegistry>,
    pub workspace_service: Arc<WorkspaceService>,
    pub ssh_credentials: Arc<SshCredentialService>,
    /// 编排事件出口：生产是 control 下行 `orchestratorEvent`（`ControlEventEmitter`）。
    pub events: Arc<dyn EventEmitter>,
}

impl HostSeed {
    /// New grants never exceed the options chosen at process start. Revoke
    /// these routes by handing off the term, without killing PTYs or ACP.
    pub(super) fn for_current_term(&self) -> Self {
        let mut term = self.clone();
        if self.follow_background {
            let now = self
                .settings
                .get_settings()
                .orchestrator
                .background
                .effective();
            term.acp_enabled &= now.acp;
            term.bots_enabled &= now.bots;
            term.automations_enabled &= now.automations;
            term.im_enabled &= now.im;
            term.prepared_engines &= now.prepared_engines && term.acp_enabled;
        }
        term
    }

    pub(super) fn same_routes(&self, other: &Self) -> bool {
        self.acp_enabled == other.acp_enabled
            && self.bots_enabled == other.bots_enabled
            && self.automations_enabled == other.automations_enabled
            && self.im_enabled == other.im_enabled
            && self.prepared_engines == other.prepared_engines
    }

    /// Shared by independently enabled ACP, Bot and Automation hosts. The private
    /// journal is opened lazily, never on a default desktop-only daemon.
    pub fn shared_acp(&self) -> Arc<cc_panes_core::services::AcpChatService> {
        self.acp
            .get_or_init(|| {
                let acp = cc_panes_core::services::AcpChatService::new_daemon(
                    self.app_paths.data_dir().join("agent-chats"),
                );
                acp.set_hosted_work(self.daemon.hosted_work());
                Arc::new(acp)
            })
            .clone()
    }

    /// ACP chats, bot mesh turns and automation runs all live on the shared
    /// process-lifetime ACP service. An idle shutdown (desktop upgrade, manifest
    /// self-check) must not stop one of them mid-turn.
    pub fn register_busy_probes(&self) {
        let (acp, bots) = (self.acp.clone(), self.bots.clone());
        self.daemon.add_busy_probe(Arc::new(move || {
            acp.get().is_some_and(|acp| acp.has_active_turns_now())
                || bots.get().is_some_and(|mesh| mesh.has_active_turns())
        }));
    }

    /// The heavy gate and the mesh peer directory outlive a term but only hold
    /// that term's follower database weakly. Clear them when the term ends so
    /// a lingering holder cannot make them write without the lease.
    pub(super) fn detach_term_database(&self) {
        if let Some(gate) = self.control.heavy.get() {
            gate.detach();
        }
        if let Some(mesh) = self.bots.get() {
            mesh.peers().detach();
        }
    }

    pub fn acp_service(&self) -> Option<Arc<cc_panes_core::services::AcpChatService>> {
        self.acp_enabled.then(|| self.shared_acp())
    }
}

/// 本任期的身份（§8.4.3 第 4 步）。
#[derive(Debug, Clone)]
pub struct TermIdentity {
    /// 会话 token（沿用上一任 manifest）。
    pub token: String,
    /// 本任期新生成的桥 token，与 manifest 里的是同一枚。
    pub bridge_token: String,
    /// 取得宿主身份的时刻；`/api/health` 与 manifest 报同一个值。
    pub started_at: u64,
}

/// 拆除时等残留线程退出期间，多久报一次还剩几个。
const LINGERING_THREAD_REPORT: Duration = Duration::from_secs(5);

/// 一个任期的工具面。
pub struct TermSurface {
    pub(super) automations: Option<super::automations::Automations>,
    runtime: Option<Runtime>,
    /// 本任期 runtime 当前活着的线程数：worker 与阻塞池（`spawn_blocking`）都算，
    /// `on_thread_start` / `on_thread_stop` 维护。拆除时限时等待它归零（见 [`Self::shutdown`]）。
    live_threads: Arc<AtomicUsize>,
    router: Router,
    cancel_cli: Arc<AtomicBool>,
    state: AppState,
}

impl TermSurface {
    /// 起本任期的 runtime，在它上面组装 `AppState` 和路由。阻塞（打开 memory.db、读配置），
    /// 调用方放在 `spawn_blocking` 里。
    pub fn build(
        seed: &HostSeed,
        db: &HostDb,
        gate: Arc<InflightGate>,
        identity: TermIdentity,
    ) -> Result<Self, String> {
        let live_threads = Arc::new(AtomicUsize::new(0));
        let (started, stopped) = (live_threads.clone(), live_threads.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("cc-panes-orchestrator-term")
            .on_thread_start(move || {
                started.fetch_add(1, Ordering::SeqCst);
            })
            .on_thread_stop(move || {
                stopped.fetch_sub(1, Ordering::SeqCst);
            })
            .enable_all()
            .build()
            .map_err(|error| format!("cannot create the term runtime: {error}"))?;
        // 构造期间 `tokio::spawn` 的东西（如果有）落在本任期 runtime 上，随它一起结束。
        let cancel_cli = Arc::new(AtomicBool::new(false));
        let built = {
            let _entered = runtime.enter();
            assemble(seed, db, gate.clone(), identity, cancel_cli.clone())
        };
        match built {
            Ok(state) => {
                let mut bridge = super::bridge_proxy::routes(
                    seed.control.clone(),
                    state.token.clone(),
                    state.bridge_token.clone(),
                );
                if seed.control.heavy.get().is_some() {
                    bridge.heavy_jobs = super::heavy::routes(
                        seed,
                        db,
                        state.task_binding_service.writer(),
                        state.token.clone(),
                    );
                }
                if let Some(mesh) = super::bots::routes(&state, seed) {
                    bridge.mesh = mesh;
                }
                let automations = super::automations::Automations::new(seed, gate);
                if let Some(scheduler) = &automations {
                    bridge.automations = scheduler.routes(&state, bridge.automations);
                }
                if let Some(service) = seed.acp_service() {
                    bridge.acp = super::acp::router(seed, &state, service, bridge.acp);
                }
                let router = build_router(state.clone(), bridge);
                Ok(Self {
                    automations,
                    runtime: Some(runtime),
                    live_threads,
                    router,
                    cancel_cli,
                    state,
                })
            }
            Err(error) => {
                runtime.shutdown_background();
                Err(error)
            }
        }
    }

    pub fn handle(&self) -> Handle {
        self.runtime
            .as_ref()
            .map(|runtime| runtime.handle().clone())
            .expect("the term runtime lives until shutdown")
    }

    pub fn router(&self) -> Router {
        self.router.clone()
    }

    pub fn cancel_commands(&self) {
        if let Some(scheduler) = &self.automations {
            scheduler.stop();
        }
        self.cancel_cli.store(true, Ordering::Release);
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// 关掉本任期 runtime，再**有上限地**等本任期的线程全部退出（Codex S8b-1 第一、二轮）。
    ///
    /// - 异步任务（一直开着的 MCP 流、长轮询）：最多等 `bound`，之后在下一个 await 点丢掉。
    /// - 已经在跑的阻塞工作（`spawn_blocking` 里的 follower 读、调用计数写、扫目录、WSL 子
    ///   进程，以及 worker 线程上正在执行的同步代码）取消不了：`shutdown_timeout` 到点就返回、
    ///   线程还在跑。接着等 `live_threads` 归零，最多到 `work_deadline`。还没开始跑的阻塞任务
    ///   随 runtime 丢掉，不会再碰库。
    /// - 到点还有线程活着：回 [`TermTeardown::Stuck`]。调用方（supervisor）据此**不**释放租约、
    ///   本进程永不再当宿主（见 `Supervisor::wedge`）；阻塞解除后线程可自行退出。
    ///
    /// 在阻塞线程上做（runtime 不能在异步上下文里阻塞关闭）。
    pub async fn shutdown(mut self, bound: Duration, work_deadline: Duration) -> TermTeardown {
        let Some(runtime) = self.runtime.take() else {
            return TermTeardown::Finished;
        };
        let live_threads = self.live_threads.clone();
        let started = std::time::Instant::now();
        let teardown = tokio::task::spawn_blocking(move || {
            runtime.shutdown_timeout(bound);
            wait_for_term_threads(&live_threads, work_deadline)
        })
        .await
        .unwrap_or_else(|error| {
            warn!(%error, "[orchestrator-term] term runtime shutdown task failed");
            // 不知道线程还在不在：按卡住处理（失败安全）。
            TermTeardown::Stuck { live_threads: 0 }
        });
        info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            ?teardown,
            "[orchestrator-term] term surface shut down"
        );
        teardown
    }
}

/// 任期工具面拆除的结局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermTeardown {
    /// 本任期 runtime 的线程全部退出了。
    Finished,
    /// 到 `work_deadline` 还有线程在跑（取消不了的阻塞工作）。
    Stuck { live_threads: usize },
}

/// 阻塞等本任期 runtime 的线程数归零（runtime 已经关了，不会再起新线程），最多到 `deadline`。
fn wait_for_term_threads(live_threads: &AtomicUsize, deadline: Duration) -> TermTeardown {
    let waiting = std::time::Instant::now();
    let mut next_report = LINGERING_THREAD_REPORT;
    loop {
        let live = live_threads.load(Ordering::SeqCst);
        if live == 0 {
            return TermTeardown::Finished;
        }
        if waiting.elapsed() >= deadline {
            return TermTeardown::Stuck { live_threads: live };
        }
        if waiting.elapsed() >= next_report {
            warn!(
                live,
                waited_ms = waiting.elapsed().as_millis() as u64,
                "[orchestrator-term] term work still running after shutdown; waiting for it"
            );
            next_report += LINGERING_THREAD_REPORT;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Drop for TermSurface {
    /// 漏掉 [`Self::shutdown`] 的路径（panic 展开等）：不阻塞地关掉 runtime。
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// 组装本任期的 `AppState`（§8.4.1 字段表）。
fn assemble(
    seed: &HostSeed,
    db: &HostDb,
    gate: Arc<InflightGate>,
    identity: TermIdentity,
    cancel_cli: Arc<AtomicBool>,
) -> Result<AppState, String> {
    let database = db.database();
    let app_paths = seed.app_paths.clone();
    let settings = seed.settings.get_settings();

    let todo_service = Arc::new(TodoService::new(Arc::new(TodoRepository::new(
        database.clone(),
    ))));
    let writer = cc_panes_core::repository::OrchestrationWriter::managed(app_paths.data_dir());
    let task_binding_service = Arc::new(TaskBindingService::new(Arc::new(
        TaskBindingRepository::with_writer(database.clone(), writer.clone()),
    )));
    let launch_history_service = Arc::new(LaunchHistoryService::new(Arc::new(
        HistoryRepository::new(database.clone()),
    )));
    let memory_db_path = app_paths.memory_db_path(settings.general.memory_db_path.as_deref());
    let (memory_service, memory_degraded) =
        match MemoryService::open_for_follower(&memory_db_path, db.path()) {
            Ok(memory) => (Arc::new(memory), false),
            Err(error) => {
                warn!(%error, path = %memory_db_path.display(),
                    "[orchestrator-term] memory storage unavailable; refusing memory writes");
                (Arc::new(MemoryService::empty_read_only()?), true)
            }
        };
    task_binding_service.set_emitter(seed.events.clone());
    let backend = seed.terminal_backend.clone();
    let session_index_repo = Arc::new(cc_panes_core::repository::SessionIndexRepository::new(
        database.clone(),
    ));
    cc_panes_core::services::session_index_roots::register_learned_roots_source(
        &session_index_repo,
    );
    let workbench = Arc::new(WorkbenchService::new(
        WorkbenchRepository::new(database.clone()),
        Arc::new(
            cc_panes_core::services::workbench::StandardWorkbenchEnvironment::new(
                launch_history_service.clone(),
                task_binding_service.clone(),
                session_index_repo,
                Arc::new(move || backend.get_all_status().unwrap_or_default()),
            ),
        ),
    ));
    let workflow = Arc::new(WorkflowService::new(Arc::new(
        WorkflowRepository::with_writer(database.clone(), writer),
    )));
    let github_cli = Arc::new(GithubCliService::for_term(cancel_cli));
    let cursor_bridge_hub = Arc::new(CursorBridgeHub::new(app_paths.clone()));
    let lease = Arc::new(db.lease_repository());
    let ui = Arc::new(DaemonUi::new(
        seed.events.clone(),
        seed.control.clone(),
        seed.terminal_backend.clone(),
    ));
    let restore = Arc::new(SessionRestoreService::new(
        database.clone(),
        app_paths.clone(),
    ));
    let sessions = super::launch::DaemonSessionBackend::new(
        seed,
        restore.clone(),
        gate.clone(),
        workflow.clone(),
    );

    let owned = seed.control.shared_mcp.get().filter(|s| s.owns_processes());
    let owns_shared_mcp = owned.is_some();
    let shared_mcp_service = owned.cloned().unwrap_or_else(|| {
        Arc::new(SharedMcpService::new_following_disk(
            &app_paths,
            DISK_FOLLOW_INTERVAL,
        ))
    });
    let hub = cc_panes_core::services::McpHubService::new(shared_mcp_service.clone());
    let hub = if owns_shared_mcp {
        hub
    } else {
        hub.following_desktop(&seed.terminal_service)
    };
    let (host, bot_names) = match super::bots::for_term(seed, &database) {
        Some(mesh) => {
            let names =
                mesh.bots().clone() as Arc<dyn cc_panes_orchestrator::host_ports::BotNameLookup>;
            (HostExtensions::new().with(mesh), Some(names))
        }
        None => (HostExtensions::new(), None),
    };
    let late_services =
        LateServices {
            // supervisor 在最终核对租约后启动本任期的工作流驱动器。
            workflow: late(Some(workflow)),
            // 只有派发路径用（S9）。
            bot_names: late(bot_names),
            acp_chat: late(seed.acp_service().map(|service| {
                service as Arc<dyn cc_panes_orchestrator::host_ports::AgentChatTitles>
            })),
            transfer: late(Some(Arc::new(
                cc_panes_core::services::TransferService::in_data_dir(app_paths.data_dir()),
            ))),
            device_tokens: late(Some(Arc::new(
                cc_panes_core::services::DeviceTokenService::in_data_dir(app_paths.data_dir()),
            ))),
            github_cli: late(Some(github_cli)),
            cursor_bridge_hub: late(Some(cursor_bridge_hub.clone())),
            // 桌面镜像代做（§8.4.4 D2，S8b-2）。
            notify_popup: Late::new(|| None),
            heavy_command_recorder: Late::new(|| None),
            session_index: Late::new(|| None),
            mcp_hub: late(Some(Arc::new(hub))),
            workbench: late(Some(workbench)),
            tab_schedules: late(Some(Arc::new(
                cc_panes_core::services::TabScheduleService::new(
                    cc_panes_core::repository::TabScheduleRepository::new(database.clone()),
                ),
            ))),
            orchestration_lease: late(Some(lease)),
        };

    Ok(AppState {
        retry_gate: Arc::new(RetryGate::default()),
        token: OrchestratorToken::new(identity.token),
        bridge_token: OrchestratorToken::new(identity.bridge_token),
        // 桌面签发、daemon 只读：同一份文件，按 mtime 热重载。daemon 监听不看来源地址。
        guest_tokens: Arc::new(
            cc_panes_orchestrator::guest_tokens::GuestTokenRegistry::in_data_dir(
                app_paths.data_dir(),
            ),
        ),
        remote_peers: Default::default(),
        started_at: identity.started_at,
        local_terminal_service: seed.terminal_service.clone(),
        terminal_backend: Arc::new(sessions),
        session_restore_service: restore,
        provider_service: seed.provider_service.clone(),
        launch_profile_service: seed.launch_profile_service.clone(),
        // 本任期自己的一份，只读、跟随磁盘（K4）。daemon 进程里给终端用的那份不动。
        shared_mcp_service,
        mcp_config_service: Arc::new(McpConfigService::new()),
        project_service: Arc::new(ProjectService::new(Arc::new(ProjectRepository::new(
            database.clone(),
        )))),
        workspace_service: seed.workspace_service.clone(),
        ssh_machine_service: Arc::new(
            SshMachineService::new(
                app_paths.data_dir().join("ssh-machines.json"),
                seed.ssh_credentials.clone(),
            )
            .following_disk(DISK_FOLLOW_INTERVAL),
        ),
        todo_service: todo_service.clone(),
        memory_service,
        task_binding_service,
        task_queue_service: Arc::new(TaskQueueService::new(
            Arc::new(TaskQueueRepository::new(database.clone())),
            app_paths.task_queue_images_dir(),
            screenshots_dir(&seed.app_paths),
        )),
        spec_service: Arc::new(SpecService::new(
            Arc::new(SpecRepository::new(database.clone())),
            todo_service,
        )),
        skill_service: Arc::new(SkillService::new()),
        external_skill_registry: seed.external_skill_registry.clone(),
        launch_history_service,
        history_watch_manager: Arc::new(HistoryWatchManager::new(Arc::new(HistoryService::new()))),
        settings_service: seed.settings.clone(),
        plan_archive_service: Arc::new(PlanArchiveService::new(Arc::new(PlanRepository::new(
            database.clone(),
        )))),
        runner_service: Arc::new(RunnerService::new(
            Arc::new(RunnerRepository::new(database.clone())),
            Arc::new(ProcessMonitorService::new()),
        )),
        dsh_service: Arc::new(DshService::new(&app_paths)),
        start_locks: Arc::new(StartLocks::default()),
        // 每任期新建：listener 注册之后没有注销接口（§8.4.3 第 5 步）。
        session_state_machine: Arc::new(SessionStateMachine::new()),
        pending_queries: cc_panes_orchestrator::service::ports::OrchestratorUi::pending_queries(
            ui.as_ref(),
        )
        .clone(),
        ui,
        notifier: Arc::new(super::notices::DaemonNotifier(seed.control.clone())),
        late_services,
        // 策略与进门（§8.4.1）。两者都不是 passthrough（trait 默认 `false`）：daemon 永远不走
        // 桌面的快路径，每次调用都过策略表和在途闸门。
        host_surface: HostSurface::new(
            Arc::new(DaemonSurfacePolicy {
                memory_degraded,
                shared_mcp_owner: owned.map(Arc::downgrade),
            }),
            Arc::new(GateAdmission::new(gate)),
        ),
        ui_tools: Arc::new(super::forwarding::ForwardingDesktopTools(
            seed.control.clone(),
        )),
        // `DesktopLateServices`（bots / bot_mesh / heavy_job_gate）不放：用它们的工具在 D 里。
        host,
        browser_control: Arc::new(UnavailableBrowserControl),
        app_paths,
        // 只在本任期追踪启动任务，持久状态由数据库记录。
        tasks: Arc::new(Mutex::new(HashMap::new())),
        last_request_times: Arc::new(RestRateLimiter::new()),
        pending_worker_reports: Arc::new(Mutex::new(HashMap::new())),
        report_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
        sent_report_keys: Arc::new(Mutex::new(SentReportCache::default())),
        failed_report_events: Arc::new(Mutex::new(FailedReportCache::default())),
        pending_directives: Arc::new(Mutex::new(HashMap::new())),
        directive_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
        pipe_event_service: Arc::new(PipeEventService::new(seed.events.clone())),
        cursor_bridge_hub,
        ai_panels: Arc::new(Mutex::new(AiPanelRegistry::default())),
        ai_panel_repo: Arc::new(AiPanelRepository::new(database.clone())),
        mcp_tool_call_stats_repo: Arc::new(McpToolCallStatsRepository::new(database)),
    })
}

fn late<T: ?Sized + Send + Sync + 'static>(value: Option<Arc<T>>) -> Late<T> {
    Late::new(move || value.clone())
}

/// 与桌面 `ScreenshotService::screenshots_dir()` 同一个目录（只取路径，不建目录）。只有任务
/// 队列的写入路径用到它（S8b-2）。取 `AppPaths` 的配置目录（生产就是 `app_config_dir()`），
/// 测试里它在 tempdir 下。
fn screenshots_dir(app_paths: &AppPaths) -> PathBuf {
    app_paths.default_data_dir().join("screenshots")
}
