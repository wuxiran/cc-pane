//! REST `/api/launch-task` 与 MCP `launch_task` 的特征测试（2.8 合并前写成，2.8b 统一后改写）。
//!
//! 2.8b（docs/121，用户确认 2026-12-14）起两侧行为统一，这里锁住统一后的行为：多个参数同时
//! 出错时谁先报、超长 prompt 只在全部校验通过后落盘、先解析工作空间再回放账号、
//! launch_history 绑定已知 resumeId、新 Codex 会话派 backfill、没有显式 workspacePath 时
//! 工作空间根相同；只带 `parentSessionId` 的派发挂到父会话的绑定上（没有就登记 leader）。
//!
//! 仍按入口区分、也锁在这里的只有对外契约：错误文本与状态码、响应形状（REST 省略空字段，
//! MCP 显式 null、多 `launchId`）、入口参数（REST 的显式 workspacePath；MCP 的 fork、内部
//! resume+prompt、调用方 launchId 推导父会话）。响应键集合另见 `rest_tests` /
//! `dispatch_tools_tests`，REST 先鉴权限流后校验见 `router_tests`。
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

/// 多个参数同时出错时先报哪个：两侧都依次查 cliTool → providerSelection → permissionMode
/// （2.8b 统一；之前 MCP 按 permissionMode → providerSelection → cliTool）。MCP 的文本只是
/// REST 的加上 `错误: ` 前缀。
#[tokio::test]
async fn launch_error_precedence_matches_between_surfaces() {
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
        ),
        (
            with(serde_json::json!({ "cliTool": "nope", "providerSelection": "weird" })),
            "Unknown cliTool 'nope'",
        ),
        (
            with(serde_json::json!({ "cliTool": "nope", "permissionMode": "bogus" })),
            "Unknown cliTool 'nope'",
        ),
        (
            with(serde_json::json!({ "providerSelection": "weird", "permissionMode": "bogus" })),
            "Unknown providerSelection 'weird'",
        ),
        (
            with(serde_json::json!({ "cliTool": "nope", "cwd": "relative" })),
            "Unknown cliTool 'nope'",
        ),
    ];
    for (body, error) in cases {
        let reply = rest_launch(&app, "/api/launch-task", body.clone()).await;
        assert_eq!(
            reply.json(),
            serde_json::json!({ "error": error }),
            "{body}"
        );
        let output = mcp_launch(app.state.clone(), body.clone(), Extensions::default()).await;
        assert_eq!(output, format!("错误: {error}"), "{body}");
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

/// 超长 prompt 只在全部校验（运行时、cwd、fork、启动档）通过之后才落盘：两侧任一校验失败都
/// 不留文件（2.8b 统一；之前 REST 在运行时校验之前落盘，两侧都在启动档校验之前落盘）。
/// 启动成功时两侧各落 1 个文件。
#[tokio::test]
async fn long_prompt_is_externalized_only_after_validation_on_both_surfaces() {
    let long_prompt = "y".repeat(9 * 1024);
    let with = |project: &str, extra: serde_json::Value| {
        let mut body = serde_json::json!({ "projectPath": project, "prompt": long_prompt });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        body
    };
    // (附加参数, 错误文本)
    let cases = [
        (
            serde_json::json!({ "cwd": "relative" }),
            "cwd must be an absolute directory",
        ),
        (
            serde_json::json!({ "runtimeKind": "mars" }),
            "Unknown runtimeKind 'mars'; expected local, wsl, or ssh",
        ),
        (
            serde_json::json!({ "profileId": "no-such-profile" }),
            "Launch profile 'no-such-profile' was not found",
        ),
    ];
    for (extra, error) in cases {
        let (app, backend, project) = launch_app();
        let reply = rest_launch(&app, "/api/launch-task", with(&project, extra.clone())).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{extra}");
        assert_eq!(
            reply.json(),
            serde_json::json!({ "error": error }),
            "{extra}"
        );
        let output = mcp_launch(
            app.state.clone(),
            with(&project, extra.clone()),
            Extensions::default(),
        )
        .await;
        assert_eq!(output, format!("错误: {error}"), "{extra}");
        assert!(prompt_files(&project).is_empty(), "{extra} 不留文件");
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

    let (app, backend, project) = launch_app();
    let reply = rest_launch(
        &app,
        "/api/launch-task",
        with(&project, serde_json::json!({})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(prompt_files(&project).len(), 1, "REST 成功落盘");
    let output = mcp_launch(
        app.state.clone(),
        with(&project, serde_json::json!({})),
        Extensions::default(),
    )
    .await;
    assert!(output.contains("\"sessionId\""), "{output}");
    assert_eq!(prompt_files(&project).len(), 2, "MCP 成功落盘");
    assert_eq!(backend.creates.lock().unwrap().len(), 2);
}

/// 建会话失败：REST 500 `Failed to create session: …`，MCP `错误: 创建会话失败: …`；两边都不登记
/// 任务、不写 launch_history、不发 launch 事件。
#[tokio::test]
async fn create_session_failure_shapes_per_surface() {
    let (app, backend, project) = launch_app();
    let creator = Arc::new(super::dispatch_tools_tests::FailingSessionCreator::default());
    let state = app.state_with_creator(creator.clone());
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

fn all_bindings(app: &TestApp) -> Vec<TaskBinding> {
    app.state
        .task_binding_service
        .query(crate::models::task_binding::TaskBindingQuery::default())
        .unwrap()
        .items
}

fn dispatch_phases(app: &TestApp) -> Vec<String> {
    app.pipe_events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event["kind"] == "dispatch")
        .map(|event| event["phase"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// MCP `launch_task` 只带 `parentSessionId`（没有 `parentBindingId`）改走持久化派发，并解析成
/// 父会话的绑定（2.8b 修复；之前 `parent_id` 为空、不发 pipe 事件，父会话只记在信封里）：
/// 父会话是已登记的 plan leader 时，子任务挂到它下面、成为 worker、发 queued → flowing →
/// delivered，与传 `parentBindingId` 相同；不另建 leader。
#[tokio::test]
async fn mcp_launch_with_parent_session_only_links_to_the_session_binding() {
    let (app, backend, project) = launch_app();
    // worker 守则让 prompt 变成多行、改走粘贴：立即就绪，免得等 10 秒粘贴超时。
    backend.ready.store(true, Ordering::SeqCst);
    let (leader, _) = register_directive_plan(&app.state.task_binding_service, &[]);
    // 子任务归属会向前端查 panes；立即应答，免得等查询超时。
    app.ui.reply_with("{\"panes\":[]}");
    let leader_session = leader.session_id.clone().expect("leader session");
    let before = all_bindings(&app).len();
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
    let items = all_bindings(&app);
    assert_eq!(items.len(), before + 1, "只多出子任务，不另建 leader");
    let binding = items.iter().find(|b| b.id == binding_id).expect("binding");
    assert_eq!(binding.parent_id.as_deref(), Some(leader.id.as_str()));
    assert_eq!(binding.role, TaskBindingRole::Worker);
    assert_eq!(binding.plan_path, leader.plan_path);
    let envelope = dispatch_envelope_from_binding(binding).expect("envelope");
    assert_eq!(
        envelope.parent_binding_id.as_deref(),
        Some(leader.id.as_str())
    );
    assert_eq!(
        envelope.parent_session_id.as_deref(),
        Some(leader_session.as_str())
    );
    assert_eq!(dispatch_phases(&app), ["queued", "flowing", "delivered"]);
}

/// 端到端（2.8b）：父会话没有任何绑定时，只带 `parentSessionId` 的 launch 先为它登记一个
/// leader（项目 / CLI 取父会话的 launch_history），worker 的 `parent_id` 指向它；worker
/// `report_to_leader` 成功，leader 会话收到 `[worker-report]`。校验失败的同类请求不留 leader。
#[tokio::test]
async fn parent_session_only_launch_registers_leader_and_worker_reports_reach_it() {
    let backend = directive_launch_backend();
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    app.ui.reply_with("{\"panes\":[]}");
    let leader_session = "leader-pty";
    backend.set_status(leader_session, SessionStatus::Idle);
    app.state.session_state_machine.on_event(
        leader_session,
        &cc_cli_adapters::CcPaneEvent::TurnEnd,
        None,
        &serde_json::json!({}),
    );
    seed_history(&app, &project, "orch-leader", leader_session);

    let rejected = mcp_launch(
        app.state.clone(),
        serde_json::json!({
            "projectPath": project, "prompt": "child", "cliTool": "claude",
            "profileId": "no-such-profile", "parentSessionId": leader_session,
        }),
        Extensions::default(),
    )
    .await;
    // 启动档是派发计划里最后一道校验：它失败时也不能已经登记了 leader。
    assert_eq!(
        rejected,
        "错误: Launch profile 'no-such-profile' was not found"
    );
    // 派发计划放行、只有启动管线才拒的输入（已注册但不能编排的 CLI、空白 prompt）同样要在
    // 登记 leader 之前拒掉。
    for (extra, expected) in [
        (
            serde_json::json!({ "cliTool": "gemini" }),
            "错误: CLI tool 'gemini' is not supported by launch_task yet; use direct terminal launch instead",
        ),
        (
            serde_json::json!({ "cliTool": "claude", "prompt": "  \n " }),
            "错误: prompt 不能为空",
        ),
    ] {
        let mut body = serde_json::json!({
            "projectPath": project, "prompt": "child", "parentSessionId": leader_session,
        });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let output = mcp_launch(app.state.clone(), body, Extensions::default()).await;
        assert_eq!(output, expected, "{extra}");
    }
    assert!(
        all_bindings(&app).is_empty(),
        "校验失败不登记 leader、不建子任务"
    );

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
    let worker_id = reply["bindingId"].as_str().expect("bindingId").to_string();
    let service = &app.state.task_binding_service;
    let leader = service
        .find_by_session_id(leader_session)
        .unwrap()
        .expect("父会话登记了 leader");
    assert_eq!(leader.role, TaskBindingRole::Leader);
    assert_eq!(leader.status, TaskBindingStatus::Running);
    assert_eq!(leader.project_path, project);
    assert_eq!(leader.cli_tool, "claude");
    let worker = service.get(&worker_id).unwrap().expect("worker");
    assert_eq!(worker.parent_id.as_deref(), Some(leader.id.as_str()));
    assert_eq!(worker.role, TaskBindingRole::Worker);
    assert_eq!(dispatch_phases(&app), ["queued", "flowing", "delivered"]);

    // 第二个子任务复用同一个 leader。
    let second: serde_json::Value = serde_json::from_str(
        &mcp_launch(
            app.state.clone(),
            serde_json::json!({
                "projectPath": project, "prompt": "child 2", "cliTool": "claude",
                "parentSessionId": leader_session,
            }),
            Extensions::default(),
        )
        .await,
    )
    .unwrap();
    let second = service
        .get(second["bindingId"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(second.parent_id.as_deref(), Some(leader.id.as_str()));
    assert_eq!(
        all_bindings(&app)
            .iter()
            .filter(|b| b.role == TaskBindingRole::Leader)
            .count(),
        1
    );

    let report: serde_json::Value = serde_json::from_str(
        &McpToolHandler::new(app.state.clone())
            .report_to_leader(Parameters(
                serde_json::from_value(serde_json::json!({
                    "workerId": worker_id, "status": "completed", "summary": "all done",
                }))
                .unwrap(),
            ))
            .await,
    )
    .unwrap();
    assert_eq!(
        report,
        serde_json::json!({ "sent": true, "skipReason": null })
    );
    let to_leader: Vec<String> = backend
        .submits()
        .into_iter()
        .filter(|(session, _)| session == leader_session)
        .map(|(_, text)| text)
        .collect();
    assert_eq!(to_leader.len(), 1, "{to_leader:?}");
    assert!(to_leader[0].contains("[worker-report]"), "{}", to_leader[0]);
    assert!(to_leader[0].contains("all done"), "{}", to_leader[0]);
}

/// 派发用的 DirectiveTestBackend：每个子会话一个不同的 PTY id，粘贴立即就绪（worker 守则让
/// prompt 变成多行、改走粘贴，不就绪会等满 10 秒超时）。
fn directive_launch_backend() -> Arc<DirectiveTestBackend> {
    let backend = Arc::new(DirectiveTestBackend::default());
    backend.distinct_sessions.store(true, Ordering::SeqCst);
    backend.paste_ready.store(true, Ordering::SeqCst);
    backend
}

/// 子会话收到的完整 prompt：启动参数里的加上粘贴进去的。
fn delivered_prompts(backend: &DirectiveTestBackend) -> String {
    backend
        .submits()
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 只带 `parentSessionId`、父会话没有绑定且不活着时：不登记 leader，子任务不挂父任务、不发
/// pipe 事件，父会话只记在信封里（修复前的行为）。两种「不活着」：终端后端不认得（`gone-pty`），
/// 以及刚退出、仍保留着 `Exited` 状态（`exited-pty`，终端服务会把退出的会话留几分钟）。
#[tokio::test]
async fn parent_session_only_launch_to_a_dead_session_stays_unlinked() {
    for parent in ["gone-pty", "exited-pty"] {
        dead_parent_session_stays_unlinked(parent).await;
    }
}

async fn dead_parent_session_stays_unlinked(parent: &str) {
    let backend = directive_launch_backend();
    backend.set_status("exited-pty", SessionStatus::Exited);
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    app.ui.reply_with("{\"panes\":[]}");
    let output = mcp_launch(
        app.state.clone(),
        serde_json::json!({
            "projectPath": project, "prompt": "child", "cliTool": "claude",
            "parentSessionId": parent,
        }),
        Extensions::default(),
    )
    .await;
    let reply: serde_json::Value =
        serde_json::from_str(&output).unwrap_or_else(|_| panic!("{output}"));
    let items = all_bindings(&app);
    assert_eq!(
        items.len(),
        1,
        "{parent}: 只有子任务，没有 leader：{items:?}"
    );
    let child = &items[0];
    assert_eq!(child.id, reply["bindingId"].as_str().unwrap());
    assert_eq!(child.parent_id, None);
    assert_eq!(child.role, TaskBindingRole::Task);
    let envelope = dispatch_envelope_from_binding(child).expect("envelope");
    assert_eq!(envelope.parent_binding_id, None);
    assert_eq!(envelope.parent_session_id.as_deref(), Some(parent));
    assert!(dispatch_phases(&app).is_empty());
    assert!(!delivered_prompts(&backend).contains("ask_leader"));
}

/// 父会话的绑定是普通任务（不是 leader）时，子任务挂在它下面但仍是 Task：report_to_leader
/// 照样能用，但 send_to_worker 不认非 worker，所以**不**注入 worker 守则（ask_leader / 等
/// [leader-directive]），免得子任务空等。父是 leader 时守则照常注入。
#[tokio::test]
async fn worker_etiquette_is_injected_only_for_children_of_a_leader() {
    let backend = directive_launch_backend();
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    app.ui.reply_with("{\"panes\":[]}");
    let service = &app.state.task_binding_service;
    let task_parent = service
        .create(
            serde_json::from_value(serde_json::json!({
                "title": "plain task", "projectPath": project, "sessionId": "task-pty",
            }))
            .unwrap(),
        )
        .unwrap();
    let (leader, _) = register_directive_plan(service, &[]);
    let leader_session = leader.session_id.clone().unwrap();

    for (parent_session, expect_worker) in [("task-pty", false), (leader_session.as_str(), true)] {
        let before = backend.submits().len();
        let output = mcp_launch(
            app.state.clone(),
            serde_json::json!({
                "projectPath": project, "prompt": "child", "cliTool": "claude",
                "parentSessionId": parent_session,
            }),
            Extensions::default(),
        )
        .await;
        let reply: serde_json::Value =
            serde_json::from_str(&output).unwrap_or_else(|_| panic!("{output}"));
        let child = service
            .get(reply["bindingId"].as_str().unwrap())
            .unwrap()
            .unwrap();
        let expected_parent = if expect_worker {
            &leader.id
        } else {
            &task_parent.id
        };
        assert_eq!(child.parent_id.as_deref(), Some(expected_parent.as_str()));
        let role = if expect_worker {
            TaskBindingRole::Worker
        } else {
            TaskBindingRole::Task
        };
        assert_eq!(child.role, role, "{parent_session}");
        let delivered: String = backend.submits()[before..]
            .iter()
            .map(|(_, text)| text.clone())
            .collect();
        assert_eq!(
            delivered.contains("ask_leader"),
            expect_worker,
            "{parent_session}: {delivered}"
        );
    }
}

/// 持久化派发（dispatch_task，以及带父字段的 launch_task）的参数错误先后与启动管线相同：
/// cliTool → providerSelection → permissionMode（2.8b；之前派发先报 permissionMode）。都在
/// 建绑定之前报。
#[tokio::test]
async fn durable_dispatch_reports_choice_errors_in_the_unified_order() {
    let backend = directive_launch_backend();
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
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
        ),
        (
            with(serde_json::json!({ "providerSelection": "weird", "permissionMode": "bogus" })),
            "Unknown providerSelection 'weird'",
        ),
        (
            with(serde_json::json!({ "cliTool": "gemini", "permissionMode": "bogus" })),
            "CLI tool 'gemini' is not supported by launch_task yet; use direct terminal launch instead",
        ),
    ];
    let handler = McpToolHandler::new(app.state.clone());
    for (body, error) in cases {
        let params: McpLaunchTaskParams = serde_json::from_value(body.clone()).unwrap();
        let output = handler
            .dispatch_task(Parameters(params), Extensions::default())
            .await;
        assert_eq!(output, format!("错误: {error}"), "{body}");
        // 同一个请求走普通 launch_task 报的也是同一个。
        let output = mcp_launch(app.state.clone(), body.clone(), Extensions::default()).await;
        assert_eq!(output, format!("错误: {error}"), "{body}");
    }
    assert!(all_bindings(&app).is_empty());
}

/// 账号回放（读 launch_history）与工作空间解析的先后两侧相同：先解析后回放（2.8b 统一；
/// 之前 REST 先回放后解析）。
#[tokio::test]
async fn account_replay_and_workspace_resolution_order_matches_between_surfaces() {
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
    assert_eq!(reads(), ["resolve_context", "replay_account"]);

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

/// launch_history 记账两侧相同（2.8b 统一）：全新的本地 Codex 会话两侧都派 backfill；
/// 已知 resumeId（去空白后）两侧都直接绑进 launch_history；resume 启动不派 backfill。
/// 之前只有 MCP 派 backfill、只有 REST 绑 resumeId。
#[tokio::test]
async fn history_resume_binding_and_codex_backfill_match_between_surfaces() {
    let (app, backend, project) = launch_app();
    let recorder = Arc::new(BackfillRecorder::default());
    let state = app.state_with_creator(recorder.clone());
    let router = rest_router(state.clone());
    let codex = serde_json::json!({ "projectPath": project, "prompt": "go", "cliTool": "codex" });

    let rest = http(
        &router,
        HttpCall::new("POST", "/api/launch-task").json(codex.clone()),
    )
    .await;
    assert_eq!(rest.status, StatusCode::OK, "{}", rest.body);
    let mcp: serde_json::Value =
        serde_json::from_str(&mcp_launch(state.clone(), codex, Extensions::default()).await)
            .unwrap();
    let events = launch_events(&app);
    let backfills = recorder.backfills.lock().unwrap().clone();
    assert_eq!(backfills.len(), 2, "两侧都派 backfill");
    assert_eq!(
        backfills[0].launch_id,
        events[0]["projectId"].as_str().unwrap()
    );
    assert_eq!(
        backfills[0].pty_session_id,
        rest.json()["sessionId"].as_str().unwrap()
    );
    assert_eq!(backfills[1].launch_id, mcp["launchId"].as_str().unwrap());

    // 显式 resume **Codex**：resume 启动本就带会话 id，两侧都不派 backfill。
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
    assert_eq!(
        mcp_record.pty_session_id.as_deref(),
        mcp["sessionId"].as_str()
    );
    assert_eq!(mcp_record.resume_session_id.as_deref(), Some("mcp-resume"));
    assert_eq!(recorder.backfills.lock().unwrap().len(), 2, "resume 不派");
}

/// 工作空间根两侧相同（2.8b）：没有显式 `workspacePath` 时都取工作空间解析结果，进建会话
/// 请求、launch 事件与 launch_history。
///
/// 保留的入口契约：REST 的显式 `workspacePath` 优先（MCP 没有这个参数，传了也忽略）；REST 没有
/// forkSessionId，传了也忽略；两边普通启动都不带派发环境变量与 adapter 选项。可选响应字段：
/// REST 省略，MCP 显式 null。
#[tokio::test]
async fn workspace_root_matches_and_contract_fields_stay_per_surface() {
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

    // REST 不带 workspacePath：与 MCP 一样取工作空间解析出的根。
    let plain = rest_launch(
        &app,
        "/api/launch-task",
        serde_json::json!({ "projectPath": project, "prompt": "go" }),
    )
    .await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    let creates = backend.creates.lock().unwrap().clone();
    assert_eq!(creates[2].workspace_path.as_deref(), Some(root.as_str()));
    let events = launch_events(&app);
    assert_eq!(events[2]["workspacePath"], root.as_str());
    let plain_record = history
        .find_by_launch_id(events[2]["projectId"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(plain_record.workspace_path.as_deref(), Some(root.as_str()));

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
