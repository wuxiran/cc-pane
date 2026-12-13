//! 2.8 前置：REST `/api/launch-task` 与 MCP `launch_task` 的差异特征测试。
//!
//! 已有覆盖（不重复）：响应键集合（`rest_tests` / `dispatch_tools_tests`）、REST 先鉴权限流后校验
//! （`router_tests`）、两边都写 `tasks` 表与 launch_history、MCP 带父字段改走持久化派发、
//! MCP Codex backfill（`app_state_tests`）。只带 `parentSessionId` 时 MCP 同样改走持久化派发，
//! 这里单独锁住。这里补上：校验与建会话失败的错误形状、多个参数同时
//! 出错时谁先报、长 prompt 落盘相对运行时校验的先后、父会话推导、REST 独有的 workspacePath /
//! resume 绑定、只有 MCP 派 Codex backfill、可选字段的 null 处理，以及 MCP 内部
//! resume+prompt。合并成一个 `LaunchService` 之后，这些差异都必须原样保留。
use super::test_support::*;
use super::*;

/// 夹具工作空间 `alpha` 的根目录（与项目目录不同，用来区分 workspacePath 的来源）。
fn workspace_root(app: &TestApp) -> String {
    let root = app.data_dir().join("workspace-root");
    std::fs::create_dir_all(&root).expect("workspace root");
    root.to_string_lossy().to_string()
}

fn registered_project(app: &TestApp) -> String {
    let project = app.data_dir().join("repo");
    std::fs::create_dir_all(&project).expect("project dir");
    let project = project.to_string_lossy().to_string();
    app.state
        .workspace_service
        .create_workspace("alpha", Some(&workspace_root(app)))
        .expect("workspace");
    app.state
        .workspace_service
        .add_project("alpha", &project)
        .expect("register project");
    project
}

fn launch_app() -> (TestApp, Arc<LaunchPromptTestBackend>, String) {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    (app, backend, project)
}

async fn rest_launch(app: &TestApp, path: &str, body: serde_json::Value) -> HttpReply {
    let router = rest_router(app.state.clone());
    http(&router, HttpCall::new("POST", path).json(body)).await
}

async fn mcp_launch(state: AppState, body: serde_json::Value, extensions: Extensions) -> String {
    let params: McpLaunchTaskParams = serde_json::from_value(body).expect("params");
    McpToolHandler::new(state)
        .launch_task(Parameters(params), extensions)
        .await
}

/// 带 `?launchId=` 的 MCP 调用上下文（与 cli-adapters 写进 MCP URL 的形状一致）。
fn caller(launch_id: &str) -> Extensions {
    let (parts, _) = http::Request::builder()
        .uri(format!("/mcp?launchId={launch_id}"))
        .body(())
        .unwrap()
        .into_parts();
    let mut extensions = Extensions::default();
    extensions.insert(parts);
    extensions
}

fn launch_events(app: &TestApp) -> Vec<serde_json::Value> {
    app.ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::LAUNCH_TASK)
        .map(|emit| emit.payload())
        .collect()
}

fn assert_no_trace(app: &TestApp, backend: &LaunchPromptTestBackend, case: &str) {
    assert!(backend.creates.lock().unwrap().is_empty(), "{case}");
    assert!(launch_events(app).is_empty(), "{case}");
    assert!(app.state.tasks.lock().unwrap().is_empty(), "{case}");
}

/// 同一个错误在两条路径上的形状：REST 400 `{"error": 英文}`，MCP `错误: 中文`（或原样透传
/// 解析器的英文串）。只有 MCP 的 fork 相关校验，REST 没有对应参数。
#[tokio::test]
async fn launch_validation_errors_keep_per_surface_shapes() {
    let (app, backend, project) = launch_app();
    let p = project.as_str();
    // (请求体, REST 错误文本, MCP 返回文本)
    let cases: Vec<(serde_json::Value, &str, String)> = vec![
        (
            serde_json::json!({ "projectPath": p, "prompt": "x", "resumeId": "r" }),
            "Cannot provide both 'prompt' and 'resumeId'",
            "错误: prompt 和 resumeId 互斥，不能同时提供".into(),
        ),
        (
            serde_json::json!({ "projectPath": p }),
            "Must provide either 'prompt' or 'resumeId'",
            "错误: 必须提供 prompt、resumeId 或 forkSessionId 其中之一".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "prompt": " \n " }),
            "'prompt' cannot be empty",
            "错误: prompt 不能为空".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "resumeId": "  " }),
            "'resumeId' cannot be empty",
            "错误: resumeId 不能为空".into(),
        ),
        (
            serde_json::json!({ "projectPath": "/not/registered", "prompt": "x" }),
            "Project path '/not/registered' is not registered",
            "错误: 项目路径 '/not/registered' 未注册".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "prompt": "x", "cliTool": "nope" }),
            "Unknown cliTool 'nope'",
            "错误: Unknown cliTool 'nope'".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "prompt": "x", "cliTool": "kimi" }),
            "CLI tool 'kimi' is not supported by launch_task yet; use direct terminal launch instead",
            "错误: CLI tool 'kimi' is not supported by launch_task yet; use direct terminal launch instead".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "prompt": "x", "providerSelection": "weird" }),
            "Unknown providerSelection 'weird'",
            "错误: Unknown providerSelection 'weird'".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "prompt": "x", "permissionMode": "bogus" }),
            "permissionMode must be default or bypassPermissions",
            "错误: permissionMode must be default or bypassPermissions".into(),
        ),
        (
            serde_json::json!({ "projectPath": p, "prompt": "x", "cwd": "relative/dir" }),
            "cwd must be an absolute directory",
            "错误: cwd must be an absolute directory".into(),
        ),
    ];
    for (body, rest_error, mcp_reply) in cases {
        let reply = rest_launch(&app, "/api/launch-task", body.clone()).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            reply.json(),
            serde_json::json!({ "error": rest_error }),
            "{body}"
        );
        let output = mcp_launch(app.state.clone(), body.clone(), Extensions::default()).await;
        assert_eq!(output, mcp_reply, "{body}");
    }

    // 只有 MCP 有 forkSessionId。
    let fork_cases = [
        (
            serde_json::json!({ "projectPath": p, "resumeId": "r", "forkSessionId": "f" }),
            "错误: resumeId 和 forkSessionId 互斥，不能同时提供",
        ),
        (
            serde_json::json!({ "projectPath": p, "forkSessionId": " -rm " }),
            "错误: forkSessionId 不是合法的会话 ID",
        ),
        (
            serde_json::json!({ "projectPath": p, "forkSessionId": "f", "cliTool": "opencode" }),
            "错误: CLI 'opencode' 不支持分叉（目前支持 claude、codex）",
        ),
    ];
    for (body, expected) in fork_cases {
        let output = mcp_launch(app.state.clone(), body.clone(), Extensions::default()).await;
        assert_eq!(output, expected, "{body}");
    }
    assert_no_trace(&app, &backend, "validation");
}

/// 多个参数同时出错时先报哪个：REST 依次查 cliTool → providerSelection → permissionMode，
/// MCP 依次查 permissionMode → providerSelection → cliTool。
#[tokio::test]
async fn launch_error_precedence_differs_between_surfaces() {
    let (app, backend, project) = launch_app();
    let base = serde_json::json!({ "projectPath": project, "prompt": "x" });
    let with = |extra: serde_json::Value| {
        let mut body = base.clone();
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    let cases = [
        (
            with(serde_json::json!({
                "cliTool": "nope", "providerSelection": "weird", "permissionMode": "bogus",
            })),
            "Unknown cliTool 'nope'",
            "错误: permissionMode must be default or bypassPermissions",
        ),
        (
            with(serde_json::json!({ "cliTool": "nope", "providerSelection": "weird" })),
            "Unknown cliTool 'nope'",
            "错误: Unknown providerSelection 'weird'",
        ),
        (
            with(serde_json::json!({ "providerSelection": "weird", "permissionMode": "bogus" })),
            "Unknown providerSelection 'weird'",
            "错误: permissionMode must be default or bypassPermissions",
        ),
        (
            with(serde_json::json!({ "cliTool": "nope", "cwd": "relative" })),
            "Unknown cliTool 'nope'",
            "错误: Unknown cliTool 'nope'",
        ),
    ];
    for (body, rest_error, mcp_reply) in cases {
        let reply = rest_launch(&app, "/api/launch-task", body.clone()).await;
        assert_eq!(
            reply.json(),
            serde_json::json!({ "error": rest_error }),
            "{body}"
        );
        let output = mcp_launch(app.state.clone(), body.clone(), Extensions::default()).await;
        assert_eq!(output, mcp_reply, "{body}");
    }
    assert_no_trace(&app, &backend, "precedence");
}

fn prompt_files(project: &str) -> Vec<PathBuf> {
    fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "md") {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&std::path::Path::new(project).join(".ccpanes"), &mut out);
    out
}

/// 超长 prompt 落盘的时机：REST 在运行时 / cwd 校验**之前**落盘（校验失败也会留下文件），
/// MCP 在运行时 / cwd / fork 校验**之后**才落盘（这些校验不过不留文件）。两侧都在启动档校验
/// 之前落盘，见 `long_prompt_leftovers_per_failure_point`。
#[tokio::test]
async fn long_prompt_is_externalized_before_runtime_checks_only_on_rest() {
    let long_prompt = "x".repeat(9000);
    let body = |project: &str| serde_json::json!({ "projectPath": project, "prompt": long_prompt, "cwd": "relative" });

    let (app, _backend, project) = launch_app();
    let reply = rest_launch(&app, "/api/launch-task", body(&project)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(prompt_files(&project).len(), 1, "REST 校验失败前已落盘");

    let (app, _backend, project) = launch_app();
    let output = mcp_launch(app.state.clone(), body(&project), Extensions::default()).await;
    assert_eq!(output, "错误: cwd must be an absolute directory");
    assert!(prompt_files(&project).is_empty(), "MCP 校验失败不留文件");
}

/// 各个校验失败点上超长 prompt（9KB）文件的残留：
/// - 运行时（未知 runtimeKind）：REST 留 1 个，MCP 不留；
/// - fork（只有 MCP）：不留；
/// - 启动档（不存在的 profileId）：两侧都在启动档校验之前落盘，都留 1 个。
#[tokio::test]
async fn long_prompt_leftovers_per_failure_point() {
    let long_prompt = "y".repeat(9 * 1024);
    let with = |project: &str, extra: serde_json::Value| {
        let mut body = serde_json::json!({ "projectPath": project, "prompt": long_prompt });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    let runtime = serde_json::json!({ "runtimeKind": "mars" });
    let runtime_error = "Unknown runtimeKind 'mars'; expected local, wsl, or ssh";
    let profile = serde_json::json!({ "profileId": "no-such-profile" });
    let profile_error = "Launch profile 'no-such-profile' was not found";

    // (附加参数, REST 错误, REST 残留数, MCP 返回, MCP 残留数)
    let cases = [
        (
            runtime,
            runtime_error,
            1usize,
            format!("错误: {runtime_error}"),
            0usize,
        ),
        (
            profile,
            profile_error,
            1,
            format!("错误: {profile_error}"),
            1,
        ),
    ];
    for (extra, rest_error, rest_left, mcp_reply, mcp_left) in cases {
        let (app, backend, project) = launch_app();
        let reply = rest_launch(&app, "/api/launch-task", with(&project, extra.clone())).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{extra}");
        assert_eq!(
            reply.json(),
            serde_json::json!({ "error": rest_error }),
            "{extra}"
        );
        assert_eq!(prompt_files(&project).len(), rest_left, "REST {extra}");
        assert!(backend.creates.lock().unwrap().is_empty());

        let (app, backend, project) = launch_app();
        let output = mcp_launch(
            app.state.clone(),
            with(&project, extra.clone()),
            Extensions::default(),
        )
        .await;
        assert_eq!(output, mcp_reply, "{extra}");
        assert_eq!(prompt_files(&project).len(), mcp_left, "MCP {extra}");
        assert!(backend.creates.lock().unwrap().is_empty());
    }

    let (app, backend, project) = launch_app();
    let output = mcp_launch(
        app.state.clone(),
        with(
            &project,
            serde_json::json!({ "forkSessionId": "fork-src", "cliTool": "opencode" }),
        ),
        Extensions::default(),
    )
    .await;
    assert_eq!(
        output,
        "错误: CLI 'opencode' 不支持分叉（目前支持 claude、codex）"
    );
    assert!(
        prompt_files(&project).is_empty(),
        "MCP fork 校验失败不留文件"
    );
    assert!(backend.creates.lock().unwrap().is_empty());
}

/// 建会话失败：REST 500 `Failed to create session: …`，MCP `错误: 创建会话失败: …`；两边都不登记
/// 任务、不写 launch_history、不发 launch 事件。
#[tokio::test]
async fn create_session_failure_shapes_per_surface() {
    let (app, backend, project) = launch_app();
    let creator = Arc::new(super::dispatch_tools_tests::FailingSessionCreator::default());
    let mut state = app.state.clone();
    state.session_creator = creator.clone();
    let body = serde_json::json!({ "projectPath": project, "prompt": "doomed" });

    let router = rest_router(state.clone());
    let reply = http(
        &router,
        HttpCall::new("POST", "/api/launch-task").json(body.clone()),
    )
    .await;
    assert_eq!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        reply.json(),
        serde_json::json!({ "error": "Failed to create session: spawn boom" })
    );

    let output = mcp_launch(state, body, Extensions::default()).await;
    assert_eq!(output, "错误: 创建会话失败: spawn boom");

    assert_eq!(creator.calls.load(Ordering::SeqCst), 2);
    assert_no_trace(&app, &backend, "create failure");
    let history = app
        .state
        .launch_history_service
        .list(100)
        .expect("history list");
    assert!(history.is_empty(), "{history:?}");
}

fn seed_history(app: &TestApp, project: &str, launch_id: &str, pty_session_id: &str) {
    app.state
        .launch_history_service
        .add_with_pty_session(
            launch_id,
            "repo",
            project,
            pty_session_id,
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
        .expect("seed caller history");
}

/// 父会话推导只在 MCP：按 `?launchId=` **先问后端**（活会话），后端没有再查 launch_history；
/// 都查不到或没带就留空。REST 即使 URL 上带 `?launchId=` 也不推导。MCP 新会话的 launchId
/// 立即可被孙会话反查（走 launch_history）。
///
/// `both-launch` 在后端与 launch_history 里指向不同会话：结果必须是后端那个。
#[tokio::test]
async fn parent_session_is_derived_only_on_mcp_from_caller_launch_id() {
    let (app, backend, project) = launch_app();
    backend
        .live_launches
        .lock()
        .unwrap()
        .insert("both-launch".into(), "live-pty".into());
    seed_history(&app, &project, "both-launch", "stale-history-pty");
    seed_history(&app, &project, "history-launch", "history-pty");
    let body = serde_json::json!({ "projectPath": project, "prompt": "child" });

    let child: serde_json::Value = serde_json::from_str(
        &mcp_launch(app.state.clone(), body.clone(), caller("both-launch")).await,
    )
    .unwrap();
    for extensions in [
        caller("history-launch"),
        caller("nobody"),
        Extensions::default(),
    ] {
        let output = mcp_launch(app.state.clone(), body.clone(), extensions).await;
        assert!(output.contains("\"sessionId\""), "{output}");
    }
    let rest = rest_launch(&app, "/api/launch-task?launchId=both-launch", body.clone()).await;
    assert_eq!(rest.status, StatusCode::OK, "{}", rest.body);
    let grandchild = mcp_launch(
        app.state.clone(),
        body,
        caller(child["launchId"].as_str().unwrap()),
    )
    .await;
    assert!(grandchild.contains("\"sessionId\""), "{grandchild}");

    let parents: Vec<Option<String>> = launch_events(&app)
        .iter()
        .map(|event| event["parentSessionId"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        parents,
        [
            Some("live-pty".to_string()),
            Some("history-pty".to_string()),
            None,
            None,
            None,
            Some(child["sessionId"].as_str().unwrap().to_string()),
        ]
    );
}

/// MCP `launch_task` 只带 `parentSessionId`（没有 `parentBindingId`）也改走持久化派发：
/// 回执带 `bindingId`，并真的建了一条 TaskBinding（普通 launch 不建）。
#[tokio::test]
async fn mcp_launch_with_parent_session_only_routes_to_durable_dispatch() {
    let (app, _backend, project) = launch_app();
    let (leader, _) = register_directive_plan(&app.state.task_binding_service, &[]);
    // 子任务归属会向前端查 panes；立即应答，免得等查询超时。
    app.ui.reply_with("{\"panes\":[]}");
    let leader_session = leader.session_id.clone().expect("leader session");
    let before = app
        .state
        .task_binding_service
        .query(crate::models::task_binding::TaskBindingQuery::default())
        .unwrap()
        .items
        .len();
    let output = mcp_launch(
        app.state.clone(),
        serde_json::json!({
            "projectPath": project, "prompt": "child", "cliTool": "claude",
            "parentSessionId": leader_session,
        }),
        Extensions::default(),
    )
    .await;
    let reply: serde_json::Value =
        serde_json::from_str(&output).unwrap_or_else(|_| panic!("{output}"));
    let binding_id = reply["bindingId"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    let items = app
        .state
        .task_binding_service
        .query(crate::models::task_binding::TaskBindingQuery::default())
        .unwrap()
        .items;
    assert_eq!(items.len(), before + 1);
    let binding = items.iter().find(|b| b.id == binding_id).expect("binding");
    // 现状：只有 parentBindingId 才设 parent_id、才发 pipe 事件；只带 parentSessionId 时父会话
    // 记在派发信封（binding metadata）里。
    assert_eq!(binding.parent_id, None);
    assert!(
        serde_json::to_string(&binding.metadata)
            .unwrap()
            .contains(&leader_session),
        "{:?}",
        binding.metadata
    );
    assert!(app.pipe_events.lock().unwrap().is_empty());
}

/// 账号回放（读 launch_history）与工作空间解析的先后保持合并前各自的顺序：REST 先回放后解析，
/// MCP 先解析后回放。两步之间若有 resume 绑定落库，顺序不同会读到不同的账号。
#[tokio::test]
async fn account_replay_and_workspace_resolution_keep_per_surface_order() {
    let (app, _backend, project) = launch_app();
    let body = serde_json::json!({ "projectPath": project, "resumeId": "src-session" });
    let reads = || -> Vec<&'static str> {
        launch_service::take_launch_step_trace()
            .into_iter()
            .filter(|step| matches!(*step, "replay_account" | "resolve_context"))
            .collect()
    };
    launch_service::take_launch_step_trace();

    let rest = rest_launch(&app, "/api/launch-task", body.clone()).await;
    assert_eq!(rest.status, StatusCode::OK, "{}", rest.body);
    assert_eq!(reads(), ["replay_account", "resolve_context"]);

    let output = mcp_launch(app.state.clone(), body, Extensions::default()).await;
    assert!(output.contains("\"sessionId\""), "{output}");
    assert_eq!(reads(), ["resolve_context", "replay_account"]);
}

/// 记录 backfill 请求的建会话端口（建会话本身同 `BackendSessionCreator`）。
#[derive(Default)]
struct BackfillRecorder {
    backfills: Mutex<Vec<LaunchHistoryBackfillRequest>>,
}

impl SessionCreator for BackfillRecorder {
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<
        crate::services::terminal_backend_state::CreatedTerminalSession,
    > {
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

/// 只有 MCP 给全新的本地 Codex 会话派 launch-history backfill；REST 不派。
/// REST 把已知 resumeId（去空白后）直接绑进 launch_history，MCP 不绑。
#[tokio::test]
async fn history_resume_binding_and_codex_backfill_differ_between_surfaces() {
    let (app, backend, project) = launch_app();
    let recorder = Arc::new(BackfillRecorder::default());
    let mut state = app.state.clone();
    state.session_creator = recorder.clone();
    let router = rest_router(state.clone());
    let codex = serde_json::json!({ "projectPath": project, "prompt": "go", "cliTool": "codex" });

    let rest = http(
        &router,
        HttpCall::new("POST", "/api/launch-task").json(codex.clone()),
    )
    .await;
    assert_eq!(rest.status, StatusCode::OK, "{}", rest.body);
    assert!(
        recorder.backfills.lock().unwrap().is_empty(),
        "REST 不派 backfill"
    );
    let mcp: serde_json::Value =
        serde_json::from_str(&mcp_launch(state.clone(), codex, Extensions::default()).await)
            .unwrap();
    let backfills = recorder.backfills.lock().unwrap().clone();
    assert_eq!(backfills.len(), 1);
    assert_eq!(backfills[0].launch_id, mcp["launchId"].as_str().unwrap());

    // 显式 resume **Codex**：resume 启动本就带会话 id，MCP 也不派 backfill。
    let resume = |id: &str| serde_json::json!({ "projectPath": project, "resumeId": id, "cliTool": "codex" });
    let rest = http(
        &router,
        HttpCall::new("POST", "/api/launch-task").json(resume("  rest-resume  ")),
    )
    .await;
    assert_eq!(rest.status, StatusCode::OK, "{}", rest.body);
    let rest_session = rest.json()["sessionId"].as_str().unwrap().to_string();
    let mcp: serde_json::Value = serde_json::from_str(
        &mcp_launch(
            state.clone(),
            resume("  mcp-resume  "),
            Extensions::default(),
        )
        .await,
    )
    .unwrap();

    let creates = backend.creates.lock().unwrap().clone();
    assert_eq!(creates[2].resume_id.as_deref(), Some("rest-resume"));
    assert_eq!(creates[3].resume_id.as_deref(), Some("mcp-resume"));
    assert_eq!(creates[2].cli_tool, CliTool::Codex);
    assert_eq!(creates[3].cli_tool, CliTool::Codex);
    let events = launch_events(&app);
    let rest_launch_id = events[2]["projectId"].as_str().unwrap();
    let history = &app.state.launch_history_service;
    let rest_record = history.find_by_launch_id(rest_launch_id).unwrap().unwrap();
    assert_eq!(
        rest_record.pty_session_id.as_deref(),
        Some(rest_session.as_str())
    );
    assert_eq!(
        rest_record.resume_session_id.as_deref(),
        Some("rest-resume")
    );
    let mcp_record = history
        .find_by_launch_id(mcp["launchId"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(mcp_record.resume_session_id, None);
    assert_eq!(recorder.backfills.lock().unwrap().len(), 1, "resume 不派");
}

/// REST 独有 `workspacePath`：进建会话请求、launch 事件与 launch_history；MCP 没有这个参数
/// （传了也忽略），workspacePath 只来自工作空间解析。REST 没有 forkSessionId，传了也忽略。
/// 两边普通启动都不带派发环境变量与 adapter 选项。可选响应字段：REST 省略，MCP 显式 null。
#[tokio::test]
async fn workspace_path_fork_and_null_fields_differ_between_surfaces() {
    let (app, backend, project) = launch_app();
    let body = serde_json::json!({
        "projectPath": project, "prompt": "go",
        "workspacePath": "/custom/ws", "forkSessionId": "fork-src",
    });

    let rest = rest_launch(&app, "/api/launch-task", body.clone()).await;
    assert_eq!(rest.status, StatusCode::OK, "{}", rest.body);
    let rest = rest.json();
    let mcp: serde_json::Value = serde_json::from_str(
        &mcp_launch(
            app.state.clone(),
            serde_json::json!({ "projectPath": project, "prompt": "go", "workspacePath": "/custom/ws" }),
            Extensions::default(),
        )
        .await,
    )
    .unwrap();

    let creates = backend.creates.lock().unwrap().clone();
    assert_eq!(creates[0].workspace_path.as_deref(), Some("/custom/ws"));
    let root = workspace_root(&app);
    assert_eq!(creates[1].workspace_path.as_deref(), Some(root.as_str()));
    for create in &creates {
        assert!(
            create.adapter_options.is_none(),
            "{:?}",
            create.adapter_options
        );
        assert!(create.extra_env.is_none(), "{:?}", create.extra_env);
        assert_eq!(create.resume_id, None);
    }

    let events = launch_events(&app);
    assert_eq!(events[0]["workspacePath"], "/custom/ws");
    assert_eq!(events[1]["workspacePath"], root.as_str());
    assert_eq!(events[0]["workspaceName"], "alpha");
    assert_eq!(events[1]["workspaceName"], "alpha");
    let history = &app.state.launch_history_service;
    let rest_record = history
        .find_by_launch_id(events[0]["projectId"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(rest_record.workspace_path.as_deref(), Some("/custom/ws"));
    let mcp_record = history
        .find_by_launch_id(mcp["launchId"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(mcp_record.workspace_path.as_deref(), Some(root.as_str()));
    assert_eq!(mcp["launchId"], events[1]["projectId"]);

    for key in ["notice", "profileId", "providerId", "providerAccountId"] {
        assert_eq!(
            mcp.get(key),
            Some(&serde_json::Value::Null),
            "MCP 显式给出 {key}: null：{mcp}"
        );
    }
    for key in [
        "notice",
        "launchProfileId",
        "providerId",
        "providerAccountId",
    ] {
        assert!(rest.get(key).is_none(), "REST 省略空的 {key}：{rest}");
    }
}

/// MCP 内部（cursor bridge）`allowResumeWithPrompt`：resume 同时带 prompt，两者都进建会话请求。
#[tokio::test]
async fn mcp_internal_resume_with_prompt_keeps_both() {
    let (app, backend, project) = launch_app();
    let mut params: McpLaunchTaskParams = serde_json::from_value(serde_json::json!({
        "projectPath": project, "prompt": "continue here", "resumeId": "r-9",
    }))
    .unwrap();
    params.allow_resume_with_prompt = true;
    let output = McpToolHandler::new(app.state.clone())
        .launch_task(Parameters(params), Extensions::default())
        .await;
    assert!(output.contains("\"sessionId\""), "{output}");
    let creates = backend.creates.lock().unwrap().clone();
    assert_eq!(creates[0].resume_id.as_deref(), Some("r-9"));
    assert_eq!(creates[0].initial_prompt.as_deref(), Some("continue here"));
}

/// 包一层 UI 端口：发 `orchestrator-launch-task` 的那一刻调用 `on_launch`（其余照转）。
struct LaunchSnapshotUi {
    inner: Arc<RecordingUi>,
    on_launch: Box<dyn Fn(&serde_json::Value) + Send + Sync>,
}

impl ports::OrchestratorUi for LaunchSnapshotUi {
    fn emit_json(&self, event: &str, payload_json: String) -> std::result::Result<(), String> {
        if event == events::LAUNCH_TASK {
            (self.on_launch)(&serde_json::from_str(&payload_json).expect("payload"));
        }
        self.inner.emit_json(event, payload_json)
    }

    fn emit_json_to(
        &self,
        target: &str,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        self.inner.emit_json_to(target, event, payload_json)
    }

    fn pending_queries(&self) -> &ports::PendingQueryMap {
        self.inner.pending_queries()
    }

    fn ccchan_say(&self, text: String, duration_ms: u64) -> std::result::Result<(), String> {
        self.inner.ccchan_say(text, duration_ms)
    }
}

/// 发 launch 事件那一刻绑定的 (session_id, status) 与事件里的 sessionId。
type BindingAtAnnounce = (Option<String>, TaskBindingStatus, String);

/// 经持久化派发进入启动管线时（只有 MCP 会这样）：建会话请求带派发环境变量；发 launch 事件
/// 之前 TaskBinding 已挂上会话并转 running（早于 dispatch_task 拿到回执后的最终回写，
/// 极短命的 worker 退出时也找得到绑定）。
#[tokio::test]
async fn dispatch_launch_injects_env_and_marks_binding_before_announce() {
    let (app, backend, project) = launch_app();
    launch_service::take_launch_step_trace();
    let bindings = app.state.task_binding_service.clone();
    let seen: Arc<Mutex<Vec<BindingAtAnnounce>>> = Arc::default();
    let seen_in_ui = seen.clone();
    let mut state = app.state.clone();
    state.ui = Arc::new(LaunchSnapshotUi {
        inner: app.ui.clone(),
        on_launch: Box::new(move |payload| {
            let items = bindings
                .query(crate::models::task_binding::TaskBindingQuery::default())
                .unwrap()
                .items;
            assert_eq!(items.len(), 1, "launch 事件时只有这一条派发绑定");
            seen_in_ui.lock().unwrap().push((
                items[0].session_id.clone(),
                items[0].status.clone(),
                payload["sessionId"].as_str().unwrap().to_string(),
            ));
        }),
    });
    let params: McpLaunchTaskParams = serde_json::from_value(
        serde_json::json!({ "projectPath": project, "prompt": "work", "cliTool": "claude" }),
    )
    .unwrap();
    let reply: serde_json::Value = serde_json::from_str(
        &McpToolHandler::new(state)
            .dispatch_task(Parameters(params), Extensions::default())
            .await,
    )
    .unwrap();
    let binding_id = reply["bindingId"].as_str().expect("bindingId").to_string();

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let (session_at_announce, status_at_announce, announced_session) = &seen[0];
    assert_eq!(
        session_at_announce.as_deref(),
        Some(announced_session.as_str())
    );
    assert_eq!(*status_at_announce, TaskBindingStatus::Running);

    let creates = backend.creates.lock().unwrap().clone();
    assert_eq!(creates.len(), 1);
    let env = creates[0].extra_env.clone().expect("派发环境变量");
    assert_eq!(
        env.get("CC_PANES_TASK_BINDING_ID").map(String::as_str),
        Some(binding_id.as_str())
    );
    assert_eq!(
        env.get("CC_PANES_DISPATCH_TASK_ID").map(String::as_str),
        Some(reply["dispatchTaskId"].as_str().expect("dispatchTaskId")),
        "{env:?}"
    );
    // 提前挂派发绑定在建会话成功日志之前（见 LaunchService::record）。
    let trace: Vec<_> = launch_service::take_launch_step_trace()
        .into_iter()
        .filter(|step| matches!(*step, "attach_dispatch_binding" | "log_session_created"))
        .collect();
    assert_eq!(trace, ["attach_dispatch_binding", "log_session_created"]);
}
