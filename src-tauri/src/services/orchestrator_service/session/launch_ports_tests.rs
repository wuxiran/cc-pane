//! 桌面启动端口实现的委托契约（docs/121 3.3）：`LaunchCtx::from(&AppState)`、
//! `DesktopSessionBackend`、`DesktopLaunchEnvironment` 只是把 core 管线的端口接到 AppState
//! 已有的那几样东西上——同一份服务句柄、同一个 `TerminalBackendState`、同一个
//! `SessionCreator`、同一个 `OrchestratorUi`。管线本身的端口契约在 core
//! `session_launch/service_tests.rs`。
use super::test_support::*;
use super::*;
use crate::services::terminal_backend_state::CreatedTerminalSession;
use crate::utils::AppResult;

/// 记下收到的 `TerminalBackendState` 指针与请求；建会话交回该状态的当前后端。
#[derive(Default)]
struct RecordingCreator {
    creates: Mutex<Vec<(usize, Option<String>)>>,
    backfills: Mutex<Vec<LaunchHistoryBackfillRequest>>,
}

impl SessionCreator for RecordingCreator {
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.creates.lock().unwrap().push((
            terminal as *const TerminalBackendState as usize,
            request.launch_id.clone(),
        ));
        Ok(CreatedTerminalSession {
            session_id: "created".to_string(),
            backend: terminal.backend(),
            reused_existing: false,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
            launch_warnings: Vec::new(),
        })
    }

    fn spawn_launch_history_backfill(
        &self,
        _launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.backfills.lock().unwrap().push(request);
    }
}

fn data_ptr<T: ?Sized>(arc: &Arc<T>) -> *const () {
    Arc::as_ptr(arc) as *const ()
}

fn backfill_request() -> LaunchHistoryBackfillRequest {
    LaunchHistoryBackfillRequest {
        launch_id: "orch-1".to_string(),
        pty_session_id: "sess-1".to_string(),
        cli_tool: "codex".to_string(),
        runtime_kind: "local".to_string(),
        wsl_distro: None,
        project_path: "/p".to_string(),
        workspace_path: Some("/p".to_string()),
        after_ts: "2026-01-01T00:00:00Z".to_string(),
    }
}

fn sample_event(session_id: &str) -> OrchestratorLaunchEvent {
    OrchestratorLaunchEvent {
        task_id: "t".into(),
        session_id: session_id.into(),
        project_path: "/p".into(),
        launch_cwd: None,
        project_id: "orch-1".into(),
        workspace_name: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: None,
        launch_profile_id: None,
        workspace_path: None,
        title: None,
        resume_id: None,
        pane_id: None,
        layout_id: None,
        layout_name: None,
        tab_id: None,
        terminal_pane_id: None,
        cli_tool: None,
        runtime_kind: "local".into(),
        runtime_source: "default".into(),
        notice: None,
        wsl: None,
        ssh: None,
        placement: None,
        parent_session_id: None,
    }
}

#[test]
fn launch_ctx_from_app_state_shares_every_handle() {
    let app = AppState::for_test(Arc::new(LaunchPromptTestBackend::default()));
    let state = &app.state;
    let ctx = LaunchCtx::from(state);
    assert!(Arc::ptr_eq(&ctx.project_service, &state.project_service));
    assert!(Arc::ptr_eq(
        &ctx.workspace_service,
        &state.workspace_service
    ));
    assert!(Arc::ptr_eq(
        &ctx.launch_history_service,
        &state.launch_history_service
    ));
    assert!(Arc::ptr_eq(
        &ctx.launch_profile_service,
        &state.launch_profile_service
    ));
    assert!(Arc::ptr_eq(&ctx.settings_service, &state.settings_service));
    assert!(Arc::ptr_eq(
        &ctx.ssh_machine_service,
        &state.ssh_machine_service
    ));
    assert!(Arc::ptr_eq(
        &ctx.session_restore_service,
        &state.session_restore_service
    ));
    assert!(Arc::ptr_eq(
        &ctx.task_binding_service,
        &state.task_binding_service
    ));
    assert!(Arc::ptr_eq(
        &ctx.history_watch_manager,
        &state.history_watch_manager
    ));
    assert!(Arc::ptr_eq(
        &ctx.cli_registry,
        state.local_terminal_service.cli_registry()
    ));
    // `tasks` 是 `get_task_status` 读的同一张表。
    assert!(Arc::ptr_eq(&ctx.tasks, &state.tasks));
}

#[test]
fn desktop_session_backend_delegates_to_terminal_state_and_creator() {
    let backend: Arc<dyn TerminalBackend> = Arc::new(LaunchPromptTestBackend::default());
    let terminal = Arc::new(TerminalBackendState::new(backend.clone()));
    let creator = Arc::new(RecordingCreator::default());
    let sessions = DesktopSessionBackend::new(terminal.clone(), creator.clone());

    assert_eq!(data_ptr(&sessions.backend()), data_ptr(&backend));
    assert_eq!(sessions.backend_kind(), TerminalBackendKind::InProcess);

    let created = sessions
        .create_session(launch_prompt_test_request())
        .expect("create");
    assert_eq!(created.session_id, "created");
    assert_eq!(
        creator.creates.lock().unwrap().clone(),
        [(
            Arc::as_ptr(&terminal) as usize,
            Some("launch-id".to_string())
        )]
    );

    // 后端种类与后端本身都跟着 `TerminalBackendState` 现读（daemon 晚到接管后立刻生效）。
    terminal.try_enable_daemon(crate::services::TerminalDaemonClient::new(
        "127.0.0.1:1",
        "token",
    ));
    assert_eq!(sessions.backend_kind(), TerminalBackendKind::Daemon);
    assert_eq!(data_ptr(&sessions.backend()), data_ptr(&terminal.backend()));
    assert_ne!(data_ptr(&sessions.backend()), data_ptr(&backend));

    let app = AppState::for_test(backend);
    sessions.spawn_launch_history_backfill(
        app.state.launch_history_service.clone(),
        backfill_request(),
    );
    assert_eq!(
        creator.backfills.lock().unwrap().clone(),
        [backfill_request()]
    );
}

#[test]
fn desktop_launch_environment_uses_the_app_state_ports() {
    let mut app = AppState::for_test(Arc::new(LaunchPromptTestBackend::default()));
    let creator = Arc::new(RecordingCreator::default());
    app.state = app.state_with_creator(creator.clone());
    let env = DesktopLaunchEnvironment::from_app_state(&app.state);

    assert_eq!(
        data_ptr(&env.backend()),
        data_ptr(&app.state.terminal_backend.backend())
    );
    assert_eq!(env.backend_kind(), app.terminal.kind());
    assert_eq!(
        env.backend_kind(),
        app.state.terminal_backend.backend_kind()
    );

    env.create_session(launch_prompt_test_request())
        .expect("create");
    assert_eq!(
        creator.creates.lock().unwrap().clone(),
        [(
            Arc::as_ptr(&app.terminal) as usize,
            Some("launch-id".to_string())
        )]
    );
    env.spawn_launch_history_backfill(app.state.launch_history_service.clone(), backfill_request());
    assert_eq!(
        creator.backfills.lock().unwrap().clone(),
        [backfill_request()]
    );

    let event = sample_event("sess-announced");
    env.announce_launch(&event).expect("announce");
    let emitted: Vec<_> = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::LAUNCH_TASK)
        .collect();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].payload()["sessionId"], "sess-announced");

    launch_service::take_launch_step_trace();
    env.observe_step("probe");
    assert_eq!(launch_service::take_launch_step_trace(), ["probe"]);
}
