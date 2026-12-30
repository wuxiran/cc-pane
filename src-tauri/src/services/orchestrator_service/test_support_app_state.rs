//! `AppState::for_test`（阶段 2.6）：不经 `AppHandle` 拼出完整的 `AppState`。
//!
//! 五个端口塞假实现（`RecordingUi`、`RecordingNotifier`、[`TestBrowserControl`]、
//! `DesktopSessionBackend` + `BackendSessionCreator`、全空的 `LateServices`），其余服务一律用内存库 + 临时目录，
//! 不启动任何桌面服务。临时目录由返回的 [`TestApp`] 持有，活到测试结束。
//! 共享状态（pending 表、队列、锁、缓存）的组织方式与 `OrchestratorService::start` 相同：
//! `pending_queries` 就是 UI 端口那一张表，两个 collaboration runtime 从同一个 AppState 取 `Arc`。
use super::test_support::{
    backend_session_creator, RecordingNotifier, RecordingPipeEmitter, RecordingUi,
};
use super::*;
use crate::services::{BrowserDomSnapshot, BrowserTabInfo};
use crate::utils::{AppError, AppResult};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;

/// `AppState::for_test` 的产物：状态本身 + 各假端口的具体类型句柄 + 临时目录守卫。
pub(super) struct TestApp {
    pub(super) state: AppState,
    /// `state.terminal_backend`（`DesktopSessionBackend`）里包着的那一份终端后端状态。
    pub(super) terminal: Arc<TerminalBackendState>,
    pub(super) ui: Arc<RecordingUi>,
    pub(super) notifier: Arc<RecordingNotifier>,
    pub(super) browser: Arc<TestBrowserControl>,
    pub(super) pipe_events: Arc<Mutex<Vec<serde_json::Value>>>,
    pub(super) turn_notify: Arc<crate::services::TurnNotifyRegistry>,
    _dir: tempfile::TempDir,
}

impl TestApp {
    pub(super) fn data_dir(&self) -> &Path {
        self._dir.path()
    }

    /// `state` 的克隆，建会话边界换成 `creator`；终端后端状态仍是 [`TestApp::terminal`] 同一份
    /// （等价于 docs/123 S6 第二片之前的 `state.session_creator = creator`）。
    pub(super) fn state_with_creator(&self, creator: Arc<dyn SessionCreator>) -> AppState {
        let mut state = self.state.clone();
        state.terminal_backend =
            Arc::new(DesktopSessionBackend::new(self.terminal.clone(), creator));
        state
    }
}

/// `AppState` 的测试构造（docs/123 S6 第三片起 `AppState` 在 `cc-panes-orchestrator`，
/// 固有 impl 写不到这里，改成扩展 trait；`AppState::for_test(..)` 写法不变）。
pub(super) trait AppStateTestExt {
    fn for_test(backend: Arc<dyn TerminalBackend>) -> TestApp;
    fn for_test_with_late_services(
        backend: Arc<dyn TerminalBackend>,
        late_services: ports::LateServices,
        desktop_late: ports::DesktopLateServices,
    ) -> TestApp;
}

impl AppStateTestExt for AppState {
    fn for_test(backend: Arc<dyn TerminalBackend>) -> TestApp {
        Self::for_test_with_late_services(
            backend,
            empty_late_services(),
            empty_desktop_late_services(),
        )
    }

    /// 同 [`AppState::for_test`]，但惰性服务解析器在构造**之前**就交进来——
    /// 想观察「构造期是否解析」的测试必须走这里，事后替换字段看不到构造过程。
    fn for_test_with_late_services(
        backend: Arc<dyn TerminalBackend>,
        late_services: ports::LateServices,
        desktop_late: ports::DesktopLateServices,
    ) -> TestApp {
        use cc_panes_core::repository as repo;
        use cc_panes_core::services as core;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let app_paths = Arc::new(AppPaths::new(Some(root.to_string_lossy().to_string())));
        let db = Arc::new(repo::Database::new_fallback().expect("fallback db"));

        let settings_service = Arc::new(SettingsService::new_with_config_path(
            root.join("config.toml"),
        ));
        let provider_service = Arc::new(ProviderService::with_secret_store(
            root.join("providers.json"),
            Arc::new(core::ProviderSecretStore::memory()),
        ));
        let cli_registry = Arc::new(cc_cli_adapters::CliToolRegistry::with_builtin_adapters());
        let ssh_credentials = Arc::new(core::SshCredentialService::new_memory());
        let local_terminal_service = Arc::new(TerminalService::new(
            settings_service.clone(),
            provider_service.clone(),
            app_paths.clone(),
            cli_registry.clone(),
            Arc::new(core::ProjectCliHooksService::new(cli_registry.clone())),
            ssh_credentials.clone(),
        ));
        let external_skill_registry = Arc::new(ExternalSkillRegistry::new(cli_registry));
        let todo_service = Arc::new(TodoService::new(Arc::new(repo::TodoRepository::new(
            db.clone(),
        ))));
        let turn_notify = Arc::new(crate::services::TurnNotifyRegistry::new());

        let terminal = Arc::new(TerminalBackendState::new(backend));
        let ui = Arc::new(RecordingUi::new());
        let notifier = Arc::new(RecordingNotifier::default());
        let browser = Arc::new(TestBrowserControl::default());
        let pipe = RecordingPipeEmitter::default();
        let pipe_events = pipe.events.clone();

        let state = AppState {
            retry_gate: Arc::new(dispatch_retry::RetryGate::default()),
            token: crate::services::OrchestratorToken::new("test-token".to_string()),
            bridge_token: crate::services::OrchestratorToken::new("test-bridge".to_string()),
            guest_tokens: Arc::new(
                cc_panes_orchestrator::guest_tokens::GuestTokenRegistry::in_memory(),
            ),
            remote_peers: Default::default(),
            started_at: 0,
            local_terminal_service,
            terminal_backend: Arc::new(DesktopSessionBackend::new(
                terminal.clone(),
                backend_session_creator(),
            )),
            session_restore_service: Arc::new(SessionRestoreService::new(
                db.clone(),
                app_paths.clone(),
            )),
            provider_service,
            launch_profile_service: Arc::new(
                LaunchProfileService::new_with_external_skill_registry(
                    root.join("launch-profiles.json"),
                    external_skill_registry.clone(),
                ),
            ),
            shared_mcp_service: Arc::new(SharedMcpService::new(&app_paths)),
            mcp_config_service: Arc::new(crate::services::McpConfigService::new()),
            project_service: Arc::new(ProjectService::new(Arc::new(repo::ProjectRepository::new(
                db.clone(),
            )))),
            workspace_service: Arc::new(WorkspaceService::new(root.join("workspaces"))),
            ssh_machine_service: Arc::new(SshMachineService::new(
                root.join("ssh-machines.json"),
                ssh_credentials,
            )),
            todo_service: todo_service.clone(),
            memory_service: Arc::new(MemoryService::new_memory().expect("memory service")),
            task_binding_service: Arc::new(crate::services::TaskBindingService::new(Arc::new(
                repo::TaskBindingRepository::new(db.clone()),
            ))),
            task_queue_service: Arc::new(TaskQueueService::new(
                Arc::new(repo::TaskQueueRepository::new(db.clone())),
                root.join("task-queue-images"),
                root.join("screenshots"),
            )),
            spec_service: Arc::new(SpecService::new(
                Arc::new(repo::SpecRepository::new(db.clone())),
                todo_service,
            )),
            skill_service: Arc::new(SkillService::new()),
            external_skill_registry,
            launch_history_service: Arc::new(LaunchHistoryService::new(Arc::new(
                repo::HistoryRepository::new(db.clone()),
            ))),
            history_watch_manager: Arc::new(core::HistoryWatchManager::new(Arc::new(
                core::HistoryService::new(),
            ))),
            settings_service,
            plan_archive_service: Arc::new(crate::services::PlanArchiveService::new(Arc::new(
                repo::PlanRepository::new(db.clone()),
            ))),
            runner_service: Arc::new(core::RunnerService::new(
                Arc::new(repo::RunnerRepository::new(db.clone())),
                Arc::new(core::ProcessMonitorService::new()),
            )),
            dsh_service: Arc::new(core::DshService::new(&app_paths)),
            start_locks: Arc::new(StartLocks::default()),
            session_state_machine: Arc::new(core::SessionStateMachine::new()),
            pending_queries: ports::OrchestratorUi::pending_queries(ui.as_ref()).clone(),
            ui: ui.clone(),
            notifier: notifier.clone(),
            late_services,
            host_surface: host_surface::HostSurface::desktop(),
            ui_tools: Arc::new(LocalDesktopTools),
            host: cc_panes_orchestrator::host_ports::HostExtensions::new().with(desktop_late),
            browser_control: browser.clone(),
            cursor_bridge_hub: Arc::new(CursorBridgeHub::new(app_paths.clone())),
            app_paths,
            tasks: Arc::new(Mutex::new(HashMap::new())),
            last_request_times: Arc::new(RestRateLimiter::new()),
            pending_worker_reports: Arc::new(Mutex::new(HashMap::new())),
            report_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
            sent_report_keys: Arc::new(Mutex::new(SentReportCache::default())),
            failed_report_events: Arc::new(Mutex::new(FailedReportCache::default())),
            pending_directives: Arc::new(Mutex::new(HashMap::new())),
            directive_delivery_locks: Arc::new(Mutex::new(HashMap::new())),
            pipe_event_service: Arc::new(PipeEventService::new(Arc::new(pipe))),
            ai_panels: Arc::new(Mutex::new(AiPanelRegistry::default())),
            ai_panel_repo: Arc::new(repo::AiPanelRepository::new(db.clone())),
            mcp_tool_call_stats_repo: Arc::new(repo::McpToolCallStatsRepository::new(db)),
        };
        TestApp {
            state,
            terminal,
            ui,
            notifier,
            browser,
            pipe_events,
            turn_notify,
            _dir: dir,
        }
    }
}

/// 惰性服务全部「尚未注册」。需要某个服务时，测试直接替换对应字段。
pub(super) fn empty_late_services() -> ports::LateServices {
    ports::LateServices {
        workflow: ports::Late::new(|| None),
        bot_names: ports::Late::new(|| None),
        acp_chat: ports::Late::new(|| None),
        transfer: ports::Late::new(|| None),
        device_tokens: ports::Late::new(|| None),
        github_cli: ports::Late::new(|| None),
        cursor_bridge_hub: ports::Late::new(|| None),
        notify_popup: ports::Late::new(|| None),
        heavy_command_recorder: ports::Late::new(|| None),
        session_index: ports::Late::new(|| None),
        mcp_hub: ports::Late::new(|| None),
        workbench: ports::Late::new(|| None),
        tab_schedules: ports::Late::new(|| None),
        orchestration_lease: ports::Late::new(|| None),
    }
}

/// 桌面专属惰性服务全部「尚未注册」。
pub(super) fn empty_desktop_late_services() -> ports::DesktopLateServices {
    ports::DesktopLateServices {
        bots: ports::Late::new(|| None),
        bot_mesh: ports::Late::new(|| None),
        heavy_job_gate: ports::Late::new(|| None),
    }
}

/// 测试用的「稍后注册」槽位：解析器每次 `get()` 都现查槽位，并记一次解析。
pub(super) struct LateSlot<T: Send + Sync + 'static> {
    value: Arc<Mutex<Option<Arc<T>>>>,
    resolutions: Arc<AtomicUsize>,
}

impl<T: Send + Sync + 'static> Default for LateSlot<T> {
    fn default() -> Self {
        Self {
            value: Arc::new(Mutex::new(None)),
            resolutions: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl<T: Send + Sync + 'static> LateSlot<T> {
    pub(super) fn late(&self) -> ports::Late<T> {
        let value = self.value.clone();
        let resolutions = self.resolutions.clone();
        ports::Late::new(move || {
            resolutions.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            value.lock().unwrap().clone()
        })
    }

    pub(super) fn register(&self, service: Arc<T>) {
        *self.value.lock().unwrap() = Some(service);
    }

    pub(super) fn resolutions(&self) -> usize {
        self.resolutions.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// 假 `BrowserControl`：记下补建与关闭；`frontend_views` 里的标签视为前端已建好 webview。
#[derive(Default)]
pub(super) struct TestBrowserControl {
    pub(super) frontend_views: Mutex<Vec<String>>,
    pub(super) ensured: Mutex<Vec<(String, String)>>,
    pub(super) closed: Mutex<Vec<String>>,
    pub(super) close_error: Mutex<Option<String>>,
}

impl BrowserControl for TestBrowserControl {
    fn contains(&self, tab_id: &str) -> bool {
        self.frontend_views
            .lock()
            .unwrap()
            .iter()
            .any(|id| id == tab_id)
            || self
                .ensured
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| id == tab_id)
    }
    fn ensure_background(&self, tab_id: &str, url: &str) -> AppResult<bool> {
        if self.contains(tab_id) {
            return Ok(false);
        }
        self.ensured
            .lock()
            .unwrap()
            .push((tab_id.to_string(), url.to_string()));
        Ok(true)
    }
    fn navigate(&self, _tab_id: &str, _url: &str) -> AppResult<()> {
        Err(AppError::from("not supported by TestBrowserControl"))
    }
    fn evaluate<'a>(&'a self, _tab_id: &'a str, _script: &'a str) -> BrowserFuture<'a, String> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn screenshot<'a>(&'a self, _tab_id: &'a str, _dir: &'a Path) -> BrowserFuture<'a, PathBuf> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn click<'a>(&'a self, _tab_id: &'a str, _x: f64, _y: f64) -> BrowserFuture<'a, ()> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn list_tabs(&self) -> AppResult<Vec<BrowserTabInfo>> {
        Ok(Vec::new())
    }
    fn snapshot<'a>(&'a self, _tab_id: &'a str) -> BrowserFuture<'a, BrowserDomSnapshot> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn click_element<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _element_id: u32,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn fill<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _element_id: u32,
        _text: &'a str,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn press_key<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _key: &'a str,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn scroll<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _delta_x: f64,
        _delta_y: f64,
    ) -> BrowserFuture<'a, ()> {
        Box::pin(async { Err(AppError::from("not supported by TestBrowserControl")) })
    }
    fn close(&self, tab_id: &str) -> AppResult<()> {
        if let Some(error) = self.close_error.lock().unwrap().clone() {
            return Err(AppError::from(error));
        }
        self.closed.lock().unwrap().push(tab_id.to_string());
        Ok(())
    }
}
