//! 启动管线对 [`LaunchEnvironment`] 端口的契约（docs/121 3.3）：用假环境跑真实的
//! `LaunchService`，钉住管线经端口做了什么、按什么顺序做。桌面实现（src-tauri
//! `DesktopLaunchEnvironment`）另有委托测试；REST / MCP 的对外差异由 src-tauri 的
//! `launch_paths_tests` 锁住，这里只看端口这一侧。
use super::*;
use crate::models::task_binding::CreateTaskBindingRequest;
use crate::repository::{Database, HistoryRepository, ProjectRepository, TaskBindingRepository};
use crate::services::{
    HistoryService, HistoryWatchManager, SshCredentialService, TaskBindingService,
};
use crate::utils::{AppError, AppPaths, AppResult};
use std::collections::VecDeque;

// ---------- 假终端后端：记录提交 / kill，按表回答 launchId 反查与 paste-ready ----------

#[derive(Default)]
struct FakeBackend {
    paste_ready: bool,
    live_launches: HashMap<String, String>,
    submits: Mutex<Vec<(String, String)>>,
    kills: Mutex<Vec<String>>,
    /// kill 返回这个错误（S4：后检补偿失败）。
    kill_error: Option<String>,
    /// kill_and_confirm 的结论；`None` = 确认退出（`Exited(0)`）。
    kill_confirmation: Option<KillConfirmation>,
    /// submit 返回这个错误（S4：粘贴失败也要跑后检）。
    submit_error: Option<String>,
    /// submit 时调用（S4：粘贴期间租约易主）。
    on_submit: Option<CreateHook>,
    /// kill 时调用（S4 复审第二轮：重建前拆旧会话期间租约易主）。
    on_kill: Option<CreateHook>,
}

impl TerminalBackend for FakeBackend {
    fn create_session(&self, _request: CoreCreateSessionRequest) -> AppResult<String> {
        Err(AppError::from(
            "建会话必须经 LaunchSessionBackend::create_session",
        ))
    }

    fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
        Ok(())
    }

    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.submits
            .lock()
            .unwrap()
            .push((session_id.to_string(), text.to_string()));
        if let Some(hook) = &self.on_submit {
            hook();
        }
        match &self.submit_error {
            Some(error) => Err(AppError::from(error.as_str())),
            None => Ok(()),
        }
    }

    fn is_paste_ready(&self, _session_id: &str) -> AppResult<bool> {
        Ok(self.paste_ready)
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, session_id: &str) -> AppResult<()> {
        self.kills.lock().unwrap().push(session_id.to_string());
        if let Some(hook) = &self.on_kill {
            hook();
        }
        match &self.kill_error {
            Some(error) => Err(AppError::from(error.as_str())),
            None => Ok(()),
        }
    }

    fn kill_and_confirm(
        &self,
        session_id: &str,
        _reason: KillReason,
        _within: std::time::Duration,
    ) -> AppResult<KillConfirmation> {
        self.kill(session_id)?;
        Ok(self
            .kill_confirmation
            .clone()
            .unwrap_or(KillConfirmation::Exited(0)))
    }

    fn get_all_status(
        &self,
    ) -> AppResult<Vec<crate::services::terminal_service::SessionStatusInfo>> {
        Ok(Vec::new())
    }

    fn get_session_status(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<crate::services::terminal_service::SessionStatusInfo>> {
        Ok(None)
    }

    fn get_session_output(
        &self,
        session_id: &str,
        _lines: usize,
    ) -> AppResult<crate::services::terminal_service::SessionOutput> {
        Ok(crate::services::terminal_service::SessionOutput {
            session_id: session_id.to_string(),
            lines: Vec::new(),
            exited: None,
            retained: None,
        })
    }

    fn get_session_replay_snapshot(
        &self,
        _session_id: &str,
    ) -> AppResult<Option<crate::models::TerminalReplaySnapshot>> {
        Ok(None)
    }

    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        Ok(self.live_launches.get(launch_id).cloned())
    }
}

// ---------- 假环境：所有端口调用记进同一本流水账 ----------

type AnnounceHook = Box<dyn Fn(&OrchestratorLaunchEvent) + Send + Sync>;
type StepHook = Box<dyn Fn(&'static str) + Send + Sync>;
type CreateHook = Box<dyn Fn() + Send + Sync>;

/// 后端与种类都可换（模拟 daemon 晚到接管）；管线每次经端口读取都记进流水账
/// （`backend` / `backend_kind`），所以「提前读」「构造时缓存」都看得见。
struct FakeEnv {
    backend: Mutex<Arc<FakeBackend>>,
    kind: Mutex<TerminalBackendKind>,
    /// 每次 create 的结果：Ok(session_id) / Err(文本)。用完后默认成功（`sess-N`）。
    outcomes: Mutex<VecDeque<Result<String, String>>>,
    creates: Mutex<Vec<CoreCreateSessionRequest>>,
    backfills: Mutex<Vec<LaunchHistoryBackfillRequest>>,
    announced: Mutex<Vec<OrchestratorLaunchEvent>>,
    /// 每次 backfill 端口被调用时，launch_history 里是否已有这次 launch 的行。
    history_row_at_backfill: Mutex<Vec<bool>>,
    journal: Mutex<Vec<String>>,
    on_announce: Option<AnnounceHook>,
    on_step: Option<StepHook>,
    /// 在 create_session 里（阻塞线程上）调用：模拟建会话期间发生的事（S4：租约易主）。
    on_create: Option<CreateHook>,
    /// 后端报的启动提示（每次 create 都带）。
    launch_warnings: Mutex<Vec<String>>,
}

impl FakeEnv {
    fn new(backend: FakeBackend, kind: TerminalBackendKind) -> Self {
        Self {
            backend: Mutex::new(Arc::new(backend)),
            kind: Mutex::new(kind),
            outcomes: Mutex::new(VecDeque::new()),
            creates: Mutex::new(Vec::new()),
            backfills: Mutex::new(Vec::new()),
            announced: Mutex::new(Vec::new()),
            history_row_at_backfill: Mutex::new(Vec::new()),
            journal: Mutex::new(Vec::new()),
            on_announce: None,
            on_step: None,
            on_create: None,
            launch_warnings: Mutex::new(Vec::new()),
        }
    }

    /// 换后端（daemon 接管）；不记流水账。
    fn take_over(&self, backend: FakeBackend, kind: TerminalBackendKind) {
        *self.backend.lock().unwrap() = Arc::new(backend);
        *self.kind.lock().unwrap() = kind;
    }

    /// 测试自己看后端用；不记流水账。
    fn fake_backend(&self) -> Arc<FakeBackend> {
        self.backend.lock().unwrap().clone()
    }

    /// 去掉后端读取的流水账：只看有副作用 / 有顺序约束的端口调用。
    fn steps(&self) -> Vec<String> {
        self.journal()
            .into_iter()
            .filter(|entry| entry != "backend" && entry != "backend_kind")
            .collect()
    }

    fn log(&self, entry: impl Into<String>) {
        self.journal.lock().unwrap().push(entry.into());
    }

    fn journal(&self) -> Vec<String> {
        self.journal.lock().unwrap().clone()
    }

    fn creates(&self) -> Vec<CoreCreateSessionRequest> {
        self.creates.lock().unwrap().clone()
    }

    fn announced(&self) -> Vec<OrchestratorLaunchEvent> {
        self.announced.lock().unwrap().clone()
    }

    fn backfills(&self) -> Vec<LaunchHistoryBackfillRequest> {
        self.backfills.lock().unwrap().clone()
    }
}

impl LaunchHistoryBackfill for FakeEnv {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.log("backfill");
        let row = launch_history_service
            .find_by_launch_id(&request.launch_id)
            .expect("history lookup");
        self.history_row_at_backfill
            .lock()
            .unwrap()
            .push(row.is_some());
        self.backfills.lock().unwrap().push(request);
    }
}

impl LaunchSessionBackend for FakeEnv {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.log("backend");
        self.fake_backend()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        self.log("backend_kind");
        *self.kind.lock().unwrap()
    }

    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.log("create");
        if let Some(hook) = &self.on_create {
            hook();
        }
        let attempt = {
            let mut creates = self.creates.lock().unwrap();
            creates.push(request.clone());
            creates.len()
        };
        let outcome = self
            .outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(format!("sess-{attempt}")));
        let session_id = outcome.map_err(|error| AppError::from(error.as_str()))?;
        Ok(CreatedTerminalSession {
            session_id,
            backend: self.fake_backend(),
            reused_existing: false,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
            launch_warnings: self.launch_warnings.lock().unwrap().clone(),
        })
    }
}

impl LaunchEnvironment for FakeEnv {
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String> {
        self.log("announce");
        if let Some(hook) = &self.on_announce {
            hook(event);
        }
        self.announced.lock().unwrap().push(event.clone());
        Ok(())
    }

    fn observe_step(&self, step: &'static str) {
        self.log(format!("step:{step}"));
        if let Some(hook) = &self.on_step {
            hook(step);
        }
    }
}

// ---------- 共享服务：内存库 + 临时目录 ----------

struct Fixture {
    ctx: LaunchCtx,
    project: String,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let db = Arc::new(Database::new_fallback().expect("fallback db"));
    let app_paths = Arc::new(AppPaths::new(Some(root.to_string_lossy().to_string())));
    let ctx = LaunchCtx {
        project_service: Arc::new(ProjectService::new(Arc::new(ProjectRepository::new(
            db.clone(),
        )))),
        workspace_service: Arc::new(WorkspaceService::new(root.join("workspaces"))),
        launch_history_service: Arc::new(LaunchHistoryService::new(Arc::new(
            HistoryRepository::new(db.clone()),
        ))),
        launch_profile_service: Arc::new(LaunchProfileService::new(
            root.join("launch-profiles.json"),
        )),
        settings_service: Arc::new(SettingsService::new_with_config_path(
            root.join("config.toml"),
        )),
        ssh_machine_service: Arc::new(SshMachineService::new(
            root.join("ssh-machines.json"),
            Arc::new(SshCredentialService::new_memory()),
        )),
        session_restore_service: Arc::new(SessionRestoreService::new(db.clone(), app_paths)),
        task_binding_service: Arc::new(TaskBindingService::new(Arc::new(
            TaskBindingRepository::new(db),
        ))),
        history_watch_manager: Arc::new(HistoryWatchManager::new(Arc::new(HistoryService::new()))),
        cli_registry: Arc::new(CliToolRegistry::with_builtin_adapters()),
        tasks: Arc::new(Mutex::new(HashMap::new())),
    };
    let project = root.join("repo");
    std::fs::create_dir_all(&project).expect("project dir");
    let project = project.to_string_lossy().to_string();
    ctx.workspace_service
        .create_workspace("alpha", Some(&root.join("ws-root").to_string_lossy()))
        .expect("workspace");
    ctx.workspace_service
        .add_project("alpha", &project)
        .expect("register project");
    Fixture {
        ctx,
        project,
        _dir: dir,
    }
}

fn spec(surface: LaunchSurface, project: &str, prompt: &str) -> LaunchSpec {
    LaunchSpec {
        surface,
        project_path: project.to_string(),
        prompt: Some(prompt.to_string()),
        resume_id: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        cwd: None,
        permission_mode: None,
        profile_id: None,
        provider_selection: None,
        workspace_name: None,
        runtime_kind: None,
        title: None,
        pane_id: None,
        layout_id: None,
        layout_name: None,
        cli_tool: None,
        placement: None,
        workspace_path: None,
        fork_session_id: None,
        allow_resume_with_prompt: false,
        adapter_options: None,
        dispatch_binding_id: None,
        dispatch_task_id: None,
        caller_launch_id: None,
        launch_fence: None,
    }
}

async fn launch(
    fx: &Fixture,
    env: &Arc<FakeEnv>,
    spec: LaunchSpec,
) -> Result<LaunchOutcome, LaunchError> {
    LaunchService::new(fx.ctx.clone(), env.clone())
        .launch(spec)
        .await
}

fn in_process_env() -> Arc<FakeEnv> {
    Arc::new(FakeEnv::new(
        FakeBackend::default(),
        TerminalBackendKind::InProcess,
    ))
}

// ---------- 契约 ----------

/// MCP 成功路径：先解析工作空间再回放账号，建会话之后才记日志步骤、最后通告一次；
/// 建会话请求、事件、`tasks` 表与 launch_history 互相对得上。
#[tokio::test]
async fn mcp_launch_goes_through_the_environment_in_order() {
    let fx = fixture();
    let env = in_process_env();
    let outcome = launch(&fx, &env, spec(LaunchSurface::Mcp, &fx.project, "hello"))
        .await
        .expect("launch");

    assert_eq!(
        env.steps(),
        [
            "step:resolve_context",
            "step:replay_account",
            "create",
            "step:log_session_created",
            "announce",
        ]
    );
    let creates = env.creates();
    assert_eq!(creates.len(), 1);
    let request = &creates[0];
    assert_eq!(
        request.launch_id.as_deref(),
        Some(outcome.launch_id.as_str())
    );
    assert!(outcome.launch_id.starts_with("orch-"));
    assert_eq!(request.initial_prompt.as_deref(), Some("hello"));
    assert_eq!(request.launch_cwd.as_deref(), Some(fx.project.as_str()));
    assert_eq!(request.workspace_name.as_deref(), Some("alpha"));
    assert_eq!(request.extra_env, None);

    let announced = env.announced();
    assert_eq!(announced.len(), 1);
    let event = &announced[0];
    assert_eq!(event.session_id, outcome.session_id);
    assert_eq!(event.task_id, outcome.task_id);
    assert_eq!(event.project_id, outcome.launch_id);
    // 出生锚点：事件里的 tab / pane 就是写进建会话请求的那一对。
    assert_eq!(event.tab_id, request.origin_tab_id);
    assert_eq!(event.terminal_pane_id, request.origin_terminal_pane_id);
    assert!(event.tab_id.is_some());
    assert_eq!(event.parent_session_id, None);

    let tasks = fx.ctx.tasks.lock().unwrap();
    let task = tasks.get(&outcome.task_id).expect("tasks row");
    assert_eq!(task.status, "launching");
    assert_eq!(task.session_id, outcome.session_id);
    drop(tasks);
    let history = fx
        .ctx
        .launch_history_service
        .find_by_launch_id(&outcome.launch_id)
        .expect("history lookup")
        .expect("history row");
    assert_eq!(
        history.pty_session_id.as_deref(),
        Some(outcome.session_id.as_str())
    );
}

/// 后端报的启动提示（请求的模型 / 推理强度没有原样生效等）交回启动方：MCP 回执的
/// `launchWarnings`；没有提示时回执里不出现这个键。
#[tokio::test]
async fn launch_warnings_from_the_backend_reach_the_caller() {
    let fx = fixture();
    let env = in_process_env();
    let outcome = launch(&fx, &env, spec(LaunchSurface::Mcp, &fx.project, "hello"))
        .await
        .expect("launch");
    assert!(outcome.launch_warnings.is_empty());
    let receipt: serde_json::Value = serde_json::from_str(&outcome.mcp_json()).unwrap();
    assert!(receipt.get("launchWarnings").is_none());

    *env.launch_warnings.lock().unwrap() = vec!["effort downgraded to high".to_string()];
    let outcome = launch(&fx, &env, spec(LaunchSurface::Mcp, &fx.project, "again"))
        .await
        .expect("launch");
    assert_eq!(outcome.launch_warnings, vec!["effort downgraded to high"]);
    let receipt: serde_json::Value = serde_json::from_str(&outcome.mcp_json()).unwrap();
    assert_eq!(
        receipt["launchWarnings"],
        serde_json::json!(["effort downgraded to high"])
    );
}

/// resume 回到源会话当时的账号：在 launch_history 里记一行（供应商 + 账号 + resume id），
/// 两个入口建会话请求里都带回这对值。回放与工作空间解析的先后两侧相同：先解析后回放
/// （docs/121 2.8b；MCP 的新建路径另见上面的测试）。
#[tokio::test]
async fn resume_replays_the_recorded_account_in_the_same_order_on_both_surfaces() {
    let fx = fixture();
    let row = fx
        .ctx
        .launch_history_service
        .add(
            "orch-source",
            "repo",
            &fx.project,
            "claude",
            "local",
            None,
            None,
            None,
            None,
            Some("anthropic-work"),
            Some("acct-7"),
            None,
            None,
            None,
            None,
        )
        .expect("history row");
    fx.ctx
        .launch_history_service
        .update_session_id(row, "conversation")
        .expect("bind resume id");

    for (surface, order) in [
        (
            LaunchSurface::Rest,
            ["step:resolve_context", "step:replay_account"],
        ),
        (
            LaunchSurface::Mcp,
            ["step:resolve_context", "step:replay_account"],
        ),
    ] {
        let env = in_process_env();
        let mut resume = spec(surface, &fx.project, "unused");
        resume.prompt = None;
        resume.resume_id = Some("conversation".to_string());
        launch(&fx, &env, resume).await.expect("resume launch");

        let mut expected: Vec<&str> = order.to_vec();
        expected.extend(["create", "step:log_session_created", "announce"]);
        assert_eq!(env.steps(), expected, "{surface:?}");
        let request = &env.creates()[0];
        assert_eq!(
            request.resume_id.as_deref(),
            Some("conversation"),
            "{surface:?}"
        );
        assert_eq!(
            request.provider_id.as_deref(),
            Some("anthropic-work"),
            "{surface:?}"
        );
        assert_eq!(
            request.provider_account_id.as_deref(),
            Some("acct-7"),
            "{surface:?}"
        );
    }
}

/// 校验失败时一个端口都不碰。
#[tokio::test]
async fn validation_failure_touches_no_port() {
    let fx = fixture();
    let env = in_process_env();
    let error = launch(&fx, &env, spec(LaunchSurface::Mcp, "/not/registered", "x"))
        .await
        .expect_err("unregistered project");
    assert_eq!(
        error,
        LaunchError::ProjectNotRegistered("/not/registered".to_string())
    );
    // 连后端都不该读（`backend()` / `backend_kind()` 也记在流水账里）。
    assert!(env.journal().is_empty(), "{:?}", env.journal());
    assert!(fx.ctx.tasks.lock().unwrap().is_empty());
}

/// 建会话失败原样回给调用方，不记 `tasks`、不写 history、不通告。
#[tokio::test]
async fn create_failure_skips_bookkeeping_and_announce() {
    let fx = fixture();
    let env = in_process_env();
    env.outcomes
        .lock()
        .unwrap()
        .push_back(Err("backend exploded".to_string()));
    let error = launch(&fx, &env, spec(LaunchSurface::Mcp, &fx.project, "hello"))
        .await
        .expect_err("create fails");
    match error {
        LaunchError::CreateSession { error, .. } => assert!(error.contains("backend exploded")),
        other => panic!("unexpected error {other:?}"),
    }
    assert_eq!(
        env.steps(),
        ["step:resolve_context", "step:replay_account", "create"]
    );
    assert!(fx.ctx.tasks.lock().unwrap().is_empty());
    assert!(env.announced().is_empty());
}

/// 经持久化派发进来：建会话请求带派发环境变量；绑定在建会话之后、成功日志之前挂上会话，
/// 通告那一刻已是 running 且带会话 id。
#[tokio::test]
async fn dispatch_binding_is_attached_before_the_log_step_and_announce() {
    let fx = fixture();
    let binding = fx
        .ctx
        .task_binding_service
        .create(
            serde_json::from_value::<CreateTaskBindingRequest>(serde_json::json!({
                "title": "worker",
                "projectPath": fx.project,
            }))
            .expect("binding request"),
        )
        .expect("create binding");
    let read_binding = {
        let bindings = fx.ctx.task_binding_service.clone();
        let binding_id = binding.id.clone();
        move || {
            let current = bindings.get(&binding_id).expect("get").expect("binding");
            (current.session_id, current.status)
        }
    };
    let seen = Arc::new(Mutex::new(None));
    let seen_at_log = Arc::new(Mutex::new(None));
    let mut env = FakeEnv::new(FakeBackend::default(), TerminalBackendKind::InProcess);
    {
        let read_binding = read_binding.clone();
        let seen = seen.clone();
        env.on_announce = Some(Box::new(move |_event| {
            *seen.lock().unwrap() = Some(read_binding());
        }));
    }
    {
        // 看真实写入而不是 `attach_dispatch_binding` 标记：标记还在、写入挪到成功日志之后，
        // 这里就会读到尚未挂会话的绑定。
        let seen_at_log = seen_at_log.clone();
        env.on_step = Some(Box::new(move |step| {
            if step == "log_session_created" {
                *seen_at_log.lock().unwrap() = Some(read_binding());
            }
        }));
    }
    let env = Arc::new(env);

    let mut spec = spec(LaunchSurface::Mcp, &fx.project, "hello");
    spec.dispatch_binding_id = Some(binding.id.clone());
    spec.dispatch_task_id = Some("dispatch-1".to_string());
    let outcome = launch(&fx, &env, spec).await.expect("launch");

    assert_eq!(
        env.steps(),
        [
            "step:resolve_context",
            "step:replay_account",
            "create",
            "step:attach_dispatch_binding",
            "step:log_session_created",
            "announce",
        ]
    );
    let extra_env = env.creates()[0].extra_env.clone().expect("dispatch env");
    assert_eq!(
        extra_env
            .get("CC_PANES_TASK_BINDING_ID")
            .map(String::as_str),
        Some(binding.id.as_str())
    );
    assert_eq!(
        extra_env
            .get("CC_PANES_DISPATCH_TASK_ID")
            .map(String::as_str),
        Some("dispatch-1")
    );
    let attached = Some((Some(outcome.session_id), TaskBindingStatus::Running));
    assert_eq!(seen_at_log.lock().unwrap().clone(), attached);
    assert_eq!(seen.lock().unwrap().clone(), attached);
}

/// 新的本地 Codex 会话两个入口都派 backfill（launch_history 行写好之后、通告之前；
/// docs/121 2.8b 起 REST 也派），扫描目录是实际启动目录（项目下的子目录），不是项目根。
#[tokio::test]
async fn codex_backfill_is_requested_on_both_surfaces() {
    let fx = fixture();
    let sub = std::path::Path::new(&fx.project).join("pkg");
    std::fs::create_dir_all(&sub).expect("sub dir");
    let env = in_process_env();
    let mut mcp = spec(LaunchSurface::Mcp, &fx.project, "hello");
    mcp.cli_tool = Some("codex".to_string());
    mcp.cwd = Some(sub.to_string_lossy().to_string());
    let outcome = launch(&fx, &env, mcp).await.expect("mcp launch");
    assert_eq!(
        env.steps(),
        [
            "step:resolve_context",
            "step:replay_account",
            "create",
            "step:log_session_created",
            "backfill",
            "announce",
        ]
    );
    let backfills = env.backfills();
    assert_eq!(backfills.len(), 1);
    assert_eq!(backfills[0].launch_id, outcome.launch_id);
    assert_eq!(backfills[0].pty_session_id, outcome.session_id);
    assert_eq!(backfills[0].cli_tool, "codex");
    let launch_cwd = env.creates()[0].launch_cwd.clone().expect("launch cwd");
    assert!(
        launch_cwd.ends_with("pkg") && launch_cwd != fx.project,
        "{launch_cwd}"
    );
    assert_eq!(
        backfills[0].workspace_path.as_deref(),
        Some(launch_cwd.as_str())
    );
    assert_eq!(backfills[0].project_path, fx.project);
    assert_eq!(*env.history_row_at_backfill.lock().unwrap(), [true]);

    let env = in_process_env();
    let mut rest = spec(LaunchSurface::Rest, &fx.project, "hello");
    rest.cli_tool = Some("codex".to_string());
    let outcome = launch(&fx, &env, rest).await.expect("rest launch");
    let backfills = env.backfills();
    assert_eq!(backfills.len(), 1);
    assert_eq!(backfills[0].launch_id, outcome.launch_id);
    assert_eq!(*env.history_row_at_backfill.lock().unwrap(), [true]);
}

/// 多行 prompt：只有进程内后端（读得到 paste-ready）等就绪后经端口给的后端粘贴；
/// daemon 后端照旧走位置参数。
#[tokio::test]
async fn multiline_prompt_is_pasted_only_on_in_process_backends() {
    let fx = fixture();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            paste_ready: true,
            ..Default::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let outcome = launch(&fx, &env, spec(LaunchSurface::Mcp, &fx.project, "a\nb"))
        .await
        .expect("launch");
    assert_eq!(env.creates()[0].initial_prompt, None);
    assert_eq!(
        env.fake_backend().submits.lock().unwrap().clone(),
        [(outcome.session_id.clone(), "a\nb".to_string())]
    );

    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            paste_ready: true,
            ..Default::default()
        },
        TerminalBackendKind::Daemon,
    ));
    launch(&fx, &env, spec(LaunchSurface::Mcp, &fx.project, "a\nb"))
        .await
        .expect("launch");
    assert_eq!(env.creates()[0].initial_prompt.as_deref(), Some("a\nb"));
    assert!(env.fake_backend().submits.lock().unwrap().is_empty());
}

/// 父会话：先问端口给的后端（daemon 里活着的会话），查不到再退回 launch_history。
#[tokio::test]
async fn parent_session_is_resolved_through_the_port_backend_then_history() {
    let fx = fixture();
    fx.ctx
        .launch_history_service
        .add_with_pty_session(
            "orch-history",
            "repo",
            &fx.project,
            "history-parent",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .expect("history row");
    let mut live = HashMap::new();
    live.insert("orch-live".to_string(), "live-parent".to_string());
    live.insert("orch-history".to_string(), "backend-wins".to_string());
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            live_launches: live,
            ..Default::default()
        },
        TerminalBackendKind::InProcess,
    ));
    for (caller, expected) in [
        ("orch-live", Some("live-parent")),
        ("orch-history", Some("backend-wins")),
        ("orch-unknown", None),
    ] {
        let mut spec = spec(LaunchSurface::Mcp, &fx.project, "hello");
        spec.caller_launch_id = Some(caller.to_string());
        launch(&fx, &env, spec).await.expect("launch");
        let event = env.announced().pop().expect("event");
        assert_eq!(event.parent_session_id.as_deref(), expected, "{caller}");
    }

    let env = in_process_env();
    let mut spec = spec(LaunchSurface::Mcp, &fx.project, "hello");
    spec.caller_launch_id = Some("orch-history".to_string());
    launch(&fx, &env, spec).await.expect("launch");
    assert_eq!(
        env.announced()[0].parent_session_id.as_deref(),
        Some("history-parent")
    );
}

/// 后端与种类在用到时才经端口读：`LaunchService` 建好之后、`launch` 之前 daemon 接管，
/// 这次启动就按 daemon 走（多行 prompt 走位置参数、不粘贴），父会话也到新后端反查。
/// 构造时缓存种类或后端的回归会在这里失败。
#[tokio::test]
async fn backend_taken_over_after_construction_is_the_one_used() {
    let fx = fixture();
    let env = Arc::new(FakeEnv::new(
        FakeBackend {
            paste_ready: true,
            ..Default::default()
        },
        TerminalBackendKind::InProcess,
    ));
    let service = LaunchService::new(fx.ctx.clone(), env.clone());
    assert!(
        env.journal().is_empty(),
        "构造时不该读后端: {:?}",
        env.journal()
    );

    let in_process = env.fake_backend();
    let mut live = HashMap::new();
    live.insert("orch-caller".to_string(), "daemon-parent".to_string());
    env.take_over(
        FakeBackend {
            paste_ready: true,
            live_launches: live,
            ..Default::default()
        },
        TerminalBackendKind::Daemon,
    );
    let daemon = env.fake_backend();

    let mut spec = spec(LaunchSurface::Mcp, &fx.project, "a\nb");
    spec.caller_launch_id = Some("orch-caller".to_string());
    service.launch(spec).await.expect("launch");

    assert_eq!(env.creates()[0].initial_prompt.as_deref(), Some("a\nb"));
    assert!(in_process.submits.lock().unwrap().is_empty());
    assert!(daemon.submits.lock().unwrap().is_empty());
    assert_eq!(
        env.announced()[0].parent_session_id.as_deref(),
        Some("daemon-parent")
    );
}

#[path = "fence_tests.rs"]
mod fence_tests;
