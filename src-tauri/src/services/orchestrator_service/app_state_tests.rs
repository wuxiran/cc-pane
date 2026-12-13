//! 阶段 2.6：基于 `AppState::for_test` 的端到端测试（MCP 工具层经真实 `McpToolHandler`）。
use super::test_support::*;
use super::*;

/// `for_test` 的共享关系与 `start()` 一致：UI 端口与 AppState 共用一张 pending 表，
/// 两个 collaboration runtime 取的是 AppState 里同一组 `Arc`。
#[test]
fn for_test_shares_queues_locks_and_caches_like_start() {
    let app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    let state = &app.state;
    let ui_pending = ports::OrchestratorUi::pending_queries(app.ui.as_ref());
    assert!(Arc::ptr_eq(&state.pending_queries, ui_pending));
    // 端口字段就是 TestApp 交出来的那几个假实现。
    assert!(std::ptr::addr_eq(
        Arc::as_ptr(&state.ui),
        Arc::as_ptr(&app.ui)
    ));
    assert!(std::ptr::addr_eq(
        Arc::as_ptr(&state.notifier),
        Arc::as_ptr(&app.notifier)
    ));
    assert!(std::ptr::addr_eq(
        Arc::as_ptr(&state.browser_control),
        Arc::as_ptr(&app.browser)
    ));

    let reports = ReportRuntime::from_app_state(state);
    assert!(Arc::ptr_eq(
        &reports.pending_worker_reports,
        &state.pending_worker_reports
    ));
    assert!(Arc::ptr_eq(
        &reports.report_delivery_locks,
        &state.report_delivery_locks
    ));
    assert!(Arc::ptr_eq(
        &reports.sent_report_keys,
        &state.sent_report_keys
    ));
    assert!(Arc::ptr_eq(
        &reports.failed_report_events,
        &state.failed_report_events
    ));
    assert!(Arc::ptr_eq(
        &reports.pipe_event_service,
        &state.pipe_event_service
    ));
    assert!(Arc::ptr_eq(
        &reports.terminal_backend,
        &state.terminal_backend
    ));
    assert!(Arc::ptr_eq(
        &reports.session_state_machine,
        &state.session_state_machine
    ));
    assert!(Arc::ptr_eq(
        &reports.task_binding_service,
        &state.task_binding_service
    ));

    let directives = DirectiveRuntime::from_app_state(state);
    assert!(Arc::ptr_eq(
        &directives.pending_directives,
        &state.pending_directives
    ));
    assert!(Arc::ptr_eq(
        &directives.directive_delivery_locks,
        &state.directive_delivery_locks
    ));
    assert!(Arc::ptr_eq(
        &directives.pipe_event_service,
        &reports.pipe_event_service
    ));
    assert!(Arc::ptr_eq(
        &directives.terminal_backend,
        &reports.terminal_backend
    ));
    assert!(Arc::ptr_eq(
        &directives.session_state_machine,
        &reports.session_state_machine
    ));
    assert!(Arc::ptr_eq(
        &directives.task_binding_service,
        &reports.task_binding_service
    ));

    // AppState 的克隆（每个 MCP 会话、REST 请求各拿一份）仍指向同一组状态。
    let cloned = state.clone();
    assert!(Arc::ptr_eq(
        &cloned.pending_worker_reports,
        &state.pending_worker_reports
    ));
    assert!(Arc::ptr_eq(&cloned.ai_panels, &state.ai_panels));
    assert!(app.data_dir().exists(), "临时目录活到 TestApp 销毁");
    assert!(app.pipe_events.lock().unwrap().is_empty());
    assert!(app.turn_notify.is_marked("pty-none").is_none());
}

/// 只替换建会话边界：会话照旧建在 AppState 当前后端上（同 `BackendSessionCreator`），
/// 另外记下建会话的时刻、请求和 backfill 请求。
#[derive(Default)]
struct RecordingSessionCreator {
    created_at: Mutex<Vec<chrono::DateTime<chrono::Utc>>>,
    requests: Mutex<Vec<CoreCreateSessionRequest>>,
    backfills: Mutex<Vec<LaunchHistoryBackfillRequest>>,
}

impl SessionCreator for RecordingSessionCreator {
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<
        crate::services::terminal_backend_state::CreatedTerminalSession,
    > {
        self.created_at.lock().unwrap().push(chrono::Utc::now());
        // 拉开「建会话」与之后时刻的间隔：backfill 起点若在建会话之后才取，必然晚于 created_at。
        std::thread::sleep(std::time::Duration::from_millis(5));
        self.requests.lock().unwrap().push(request.clone());
        BackendSessionCreator.create_session(terminal, request)
    }

    fn spawn_launch_history_backfill(
        &self,
        _launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.backfills.lock().unwrap().push(request);
    }
}

/// 建一个注册在工作空间里的真实项目目录，返回它的路径。
fn registered_project(app: &TestApp) -> String {
    let project = app.data_dir().join("repo");
    std::fs::create_dir_all(&project).expect("project dir");
    let project = project.to_string_lossy().to_string();
    app.state
        .workspace_service
        .create_workspace("alpha", None)
        .expect("workspace");
    app.state
        .workspace_service
        .add_project("alpha", &project)
        .expect("register project");
    project
}

async fn run_mcp_launch_task(
    app: &TestApp,
    creator: &Arc<RecordingSessionCreator>,
    params: serde_json::Value,
) -> serde_json::Value {
    let mut state = app.state.clone();
    state.session_creator = creator.clone();
    let params: McpLaunchTaskParams = serde_json::from_value(params).expect("params");
    let output = McpToolHandler::new(state)
        .launch_task(Parameters(params), Extensions::default())
        .await;
    serde_json::from_str(&output).unwrap_or_else(|_| panic!("launch_task failed: {output}"))
}

/// 2B 审阅遗留：MCP `launch_task` 经 `create_launch_session_with_backfill_start` 建会话
/// （backfill 起点早于建 PTY），落 launch_history 后经 `spawn_codex_launch_history_backfill_if_needed`
/// 派且只派一次 backfill，参数取实际的 launch id / 会话 / 启动目录。
#[tokio::test]
async fn mcp_launch_task_codex_spawns_backfill_with_pre_creation_start() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    let creator = Arc::new(RecordingSessionCreator::default());

    let reply = run_mcp_launch_task(
        &app,
        &creator,
        serde_json::json!({ "projectPath": project, "prompt": "hello", "cliTool": "codex" }),
    )
    .await;

    let session_id = reply["sessionId"].as_str().expect("sessionId").to_string();
    let launch_id = reply["launchId"].as_str().expect("launchId").to_string();
    assert_eq!(reply["status"], "launching");
    assert_eq!(reply["runtimeKind"], "local");
    assert_eq!(session_id, "launch-session-1");

    let requests = creator.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1, "只经端口建一次会话");
    assert_eq!(requests[0].launch_id.as_deref(), Some(launch_id.as_str()));
    assert_eq!(requests[0].cli_tool, CliTool::Codex);
    assert_eq!(backend.creates.lock().unwrap().len(), 1);

    let backfills = creator.backfills.lock().unwrap().clone();
    assert_eq!(backfills.len(), 1, "fresh local codex 必须派一次 backfill");
    let backfill = &backfills[0];
    let created_at = creator.created_at.lock().unwrap()[0];
    let after = chrono::DateTime::parse_from_rfc3339(&backfill.after_ts).expect("after_ts");
    assert!(
        after <= created_at,
        "backfill 起点必须在建会话之前取: after_ts={} created_at={created_at}",
        backfill.after_ts
    );
    assert_eq!(
        backfill,
        &LaunchHistoryBackfillRequest {
            launch_id: launch_id.clone(),
            pty_session_id: session_id.clone(),
            cli_tool: "codex".to_string(),
            runtime_kind: "local".to_string(),
            wsl_distro: None,
            project_path: project.clone(),
            workspace_path: requests[0].launch_cwd.clone(),
            after_ts: backfill.after_ts.clone(),
        }
    );

    // backfill 依赖的 launch_history 行已落库，且前端只收到一次 launch 事件。
    let record = app
        .state
        .launch_history_service
        .find_by_launch_id(&launch_id)
        .expect("query history")
        .expect("history row");
    assert_eq!(record.pty_session_id.as_deref(), Some(session_id.as_str()));
    let launches: Vec<_> = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::LAUNCH_TASK)
        .collect();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].payload()["sessionId"], session_id.as_str());
}

/// 非 Codex 的 launch 不派 backfill，其余路径相同。
#[tokio::test]
async fn mcp_launch_task_claude_skips_backfill() {
    let app = AppState::for_test(Arc::new(LaunchPromptTestBackend::default()));
    let project = registered_project(&app);
    let creator = Arc::new(RecordingSessionCreator::default());

    let reply = run_mcp_launch_task(
        &app,
        &creator,
        serde_json::json!({ "projectPath": project, "prompt": "hello", "cliTool": "claude" }),
    )
    .await;

    assert_eq!(reply["sessionId"], "launch-session-1");
    assert_eq!(creator.requests.lock().unwrap().len(), 1);
    assert!(creator.backfills.lock().unwrap().is_empty());
}
