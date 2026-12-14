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
        Ok(())
    }

    fn is_paste_ready(&self, _session_id: &str) -> AppResult<bool> {
        Ok(self.paste_ready)
    }

    fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
        Ok(())
    }

    fn kill(&self, session_id: &str) -> AppResult<()> {
        self.kills.lock().unwrap().push(session_id.to_string());
        Ok(())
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

struct FakeEnv {
    backend: Arc<FakeBackend>,
    kind: TerminalBackendKind,
    /// 每次 create 的结果：Ok(session_id) / Err(文本)。用完后默认成功（`sess-N`）。
    outcomes: Mutex<VecDeque<Result<String, String>>>,
    creates: Mutex<Vec<CoreCreateSessionRequest>>,
    backfills: Mutex<Vec<LaunchHistoryBackfillRequest>>,
    announced: Mutex<Vec<OrchestratorLaunchEvent>>,
    journal: Mutex<Vec<String>>,
    on_announce: Option<AnnounceHook>,
}

impl FakeEnv {
    fn new(backend: FakeBackend, kind: TerminalBackendKind) -> Self {
        Self {
            backend: Arc::new(backend),
            kind,
            outcomes: Mutex::new(VecDeque::new()),
            creates: Mutex::new(Vec::new()),
            backfills: Mutex::new(Vec::new()),
            announced: Mutex::new(Vec::new()),
            journal: Mutex::new(Vec::new()),
            on_announce: None,
        }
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
        _launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.log("backfill");
        self.backfills.lock().unwrap().push(request);
    }
}

impl LaunchSessionBackend for FakeEnv {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.backend.clone()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        self.kind
    }

    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.log("create");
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
            backend: self.backend.clone(),
            reused_existing: false,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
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
        env.journal(),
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

/// REST 先回放账号再解析工作空间（合并前的顺序），其余顺序与 MCP 相同。
#[tokio::test]
async fn rest_launch_replays_account_before_resolving_context() {
    let fx = fixture();
    let env = in_process_env();
    launch(&fx, &env, spec(LaunchSurface::Rest, &fx.project, "hello"))
        .await
        .expect("launch");
    assert_eq!(
        env.journal(),
        [
            "step:replay_account",
            "step:resolve_context",
            "create",
            "step:log_session_created",
            "announce",
        ]
    );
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
    assert!(env.journal().is_empty());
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
        env.journal(),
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
    let bindings = fx.ctx.task_binding_service.clone();
    let binding_id = binding.id.clone();
    let seen = Arc::new(Mutex::new(None));
    let seen_in_hook = seen.clone();
    let mut env = FakeEnv::new(FakeBackend::default(), TerminalBackendKind::InProcess);
    env.on_announce = Some(Box::new(move |_event| {
        let current = bindings.get(&binding_id).expect("get").expect("binding");
        *seen_in_hook.lock().unwrap() = Some((current.session_id, current.status));
    }));
    let env = Arc::new(env);

    let mut spec = spec(LaunchSurface::Mcp, &fx.project, "hello");
    spec.dispatch_binding_id = Some(binding.id.clone());
    spec.dispatch_task_id = Some("dispatch-1".to_string());
    let outcome = launch(&fx, &env, spec).await.expect("launch");

    assert_eq!(
        env.journal(),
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
    assert_eq!(
        seen.lock().unwrap().clone(),
        Some((Some(outcome.session_id), TaskBindingStatus::Running))
    );
}

/// 新的本地 Codex 会话只在 MCP 上派 backfill（记账之后、通告之前），扫描目录是实际启动目录。
#[tokio::test]
async fn codex_backfill_is_requested_only_on_mcp() {
    let fx = fixture();
    let env = in_process_env();
    let mut mcp = spec(LaunchSurface::Mcp, &fx.project, "hello");
    mcp.cli_tool = Some("codex".to_string());
    let outcome = launch(&fx, &env, mcp).await.expect("mcp launch");
    assert_eq!(
        env.journal(),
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
    assert_eq!(
        backfills[0].workspace_path.as_deref(),
        Some(fx.project.as_str())
    );

    let env = in_process_env();
    let mut rest = spec(LaunchSurface::Rest, &fx.project, "hello");
    rest.cli_tool = Some("codex".to_string());
    launch(&fx, &env, rest).await.expect("rest launch");
    assert!(env.backfills().is_empty());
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
        env.backend.submits.lock().unwrap().clone(),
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
    assert!(env.backend.submits.lock().unwrap().is_empty());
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
