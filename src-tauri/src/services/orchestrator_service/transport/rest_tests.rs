//! 1.10 前置：REST handler 的请求级特征测试（经生产 `build_router`）——launch / projects /
//! task-status、会话 I/O、ccchan、hook-event 状态跃迁、session-started / identity-cleared、
//! memory recall、plan-as-memory。鉴权、限流、404/405 与 middleware 顺序见 `router_tests.rs`。
use super::test_support::*;
use super::*;

fn app_with(backend: Arc<dyn TerminalBackend>) -> TestApp {
    AppState::for_test(backend)
}

/// 建一个注册在工作空间 `alpha` 里的真实项目目录，返回它的路径。
fn registered_project(app: &TestApp, name: &str) -> String {
    let project = app.data_dir().join(name);
    std::fs::create_dir_all(&project).expect("project dir");
    let project = project.to_string_lossy().to_string();
    if app.state.workspace_service.get_workspace("alpha").is_err() {
        app.state
            .workspace_service
            .create_workspace("alpha", None)
            .expect("workspace");
    }
    app.state
        .workspace_service
        .add_project("alpha", &project)
        .expect("register project");
    project
}

fn post(path: &str, body: serde_json::Value) -> HttpCall<'_> {
    HttpCall::new("POST", path).json(body)
}

/// REST launch 在建会话之前做完全部校验（顺序：互斥 → 必填 → 空 prompt → 空 resumeId →
/// 白名单 → cliTool），错误体是 `ApiError`，且不建任何会话。
#[tokio::test]
async fn rest_launch_task_validates_before_creating_a_session() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = app_with(backend.clone());
    let project = registered_project(&app, "repo");
    let router = rest_router(app.state.clone());
    let cases = [
        (
            serde_json::json!({ "projectPath": project, "prompt": "p", "resumeId": "r" }),
            "Cannot provide both 'prompt' and 'resumeId'".to_string(),
        ),
        (
            serde_json::json!({ "projectPath": project }),
            "Must provide either 'prompt' or 'resumeId'".to_string(),
        ),
        (
            serde_json::json!({ "projectPath": project, "prompt": "  " }),
            "'prompt' cannot be empty".to_string(),
        ),
        (
            serde_json::json!({ "projectPath": project, "resumeId": "  " }),
            "'resumeId' cannot be empty".to_string(),
        ),
        (
            serde_json::json!({ "projectPath": "/not/registered", "prompt": "p" }),
            "Project path '/not/registered' is not registered".to_string(),
        ),
        (
            serde_json::json!({ "projectPath": project, "prompt": "p", "cliTool": "nope" }),
            "Unknown cliTool 'nope'".to_string(),
        ),
        (
            serde_json::json!({
                "projectPath": project, "prompt": "p", "providerSelection": "weird",
            }),
            "Unknown providerSelection 'weird'".to_string(),
        ),
    ];
    for (body, error) in cases {
        let reply = http(&router, post("/api/launch-task", body.clone())).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            reply.json(),
            serde_json::json!({ "error": error }),
            "{body}"
        );
    }
    assert!(backend.creates.lock().unwrap().is_empty());
    assert!(app.ui.emitted().is_empty());
}

/// REST launch 成功路径（2.8 合并两份 launch 前的基线）：
/// - 响应键集合固定（没有 `launchId`，可选键缺省时省略）；
/// - `tasks` 表登记该任务，`/api/task-status/{taskId}` 查得到（不暴露 `createdAt`）；
/// - launch_history 以事件里的 `projectId` 为 launch id 落库，绑定实际会话；
/// - `orchestrator-launch-task` 只发一次，`parentSessionId` 留空（REST 没有调用方上下文）。
#[tokio::test]
async fn rest_launch_task_creates_session_records_history_and_announces_once() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = app_with(backend.clone());
    let project = registered_project(&app, "repo");
    let router = rest_router(app.state.clone());

    let reply = http(
        &router,
        post(
            "/api/launch-task",
            serde_json::json!({ "projectPath": project, "prompt": "hello", "title": "T" }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let body = reply.json();
    let mut keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "runtimeKind",
            "runtimeSource",
            "sessionId",
            "status",
            "taskId"
        ]
    );
    assert_eq!(body["status"], "launching");
    assert_eq!(body["runtimeKind"], "local");
    assert_eq!(body["sessionId"], "launch-session-1");
    let task_id = body["taskId"].as_str().unwrap().to_string();

    let creates = backend.creates.lock().unwrap().clone();
    assert_eq!(creates.len(), 1);
    assert_eq!(creates[0].cli_tool, CliTool::Claude);
    assert_eq!(creates[0].initial_prompt.as_deref(), Some("hello"));

    let launches: Vec<_> = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::LAUNCH_TASK)
        .collect();
    assert_eq!(launches.len(), 1);
    let event = launches[0].payload();
    assert_eq!(event["taskId"], task_id.as_str());
    assert_eq!(event["sessionId"], "launch-session-1");
    assert_eq!(event["title"], "T");
    assert!(event.get("parentSessionId").is_none());
    let launch_id = event["projectId"].as_str().unwrap();
    assert!(launch_id.starts_with("orch-"), "{launch_id}");
    assert_eq!(creates[0].launch_id.as_deref(), Some(launch_id));
    let record = app
        .state
        .launch_history_service
        .find_by_launch_id(launch_id)
        .unwrap()
        .expect("history row");
    assert_eq!(record.pty_session_id.as_deref(), Some("launch-session-1"));
    assert_eq!(record.cli_tool, "claude");

    assert_eq!(
        app.state.tasks.lock().unwrap()[&task_id].status,
        "launching"
    );
    let status = http(
        &router,
        HttpCall::new("GET", &format!("/api/task-status/{task_id}")),
    )
    .await;
    // 查询时按后端会话状态刷新：测试后端的会话表是空的，任务随之标成 exited。
    assert_eq!(status.status, StatusCode::OK);
    assert_eq!(
        status.json(),
        serde_json::json!({
            "taskId": task_id,
            "sessionId": "launch-session-1",
            "status": "exited",
            "error": null,
        })
    );
}

#[tokio::test]
async fn rest_task_status_unknown_task_is_404() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let router = rest_router(app.state.clone());
    let reply = http(&router, HttpCall::new("GET", "/api/task-status/ghost")).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.json()["error"], "Task 'ghost' not found");
}

/// `/api/projects`：先 DB 项目（无 workspaceName），再工作空间项目；同一路径只出现一次。
#[tokio::test]
async fn rest_list_projects_merges_db_and_workspace_projects_without_duplicates() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let shared = registered_project(&app, "shared");
    let only_ws = registered_project(&app, "only-ws");
    let db = app.state.project_service.add_project(&shared).unwrap();
    let router = rest_router(app.state.clone());

    let reply = http(&router, HttpCall::new("GET", "/api/projects")).await;
    assert_eq!(reply.status, StatusCode::OK);
    let projects = reply.json()["projects"].as_array().unwrap().clone();
    assert_eq!(projects.len(), 2, "{projects:?}");
    assert_eq!(projects[0]["id"], db.id.to_string());
    assert_eq!(projects[0]["path"], shared.as_str());
    assert_eq!(projects[0]["workspaceName"], serde_json::Value::Null);
    assert_eq!(projects[1]["path"], only_ws.as_str());
    assert_eq!(projects[1]["name"], "only-ws");
    assert_eq!(projects[1]["workspaceName"], "alpha");
}

/// 会话 I/O：列表与单个状态来自后端；写入先过容错解码；提交、kill 落到后端；未知会话 404。
#[tokio::test]
async fn rest_session_io_routes_reach_the_backend() {
    let backend = Arc::new(DirectiveTestBackend::default());
    backend.set_status("s1", SessionStatus::Idle);
    let app = app_with(backend.clone());
    let router = rest_router(app.state.clone());

    let list = http(&router, HttpCall::new("GET", "/api/sessions")).await;
    assert_eq!(list.status, StatusCode::OK);
    let sessions = list.json()["sessions"].as_array().unwrap().clone();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["sessionId"], "s1");
    let mut keys: Vec<&str> = sessions[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["lastOutputAt", "sessionId", "status"]);

    let one = http(&router, HttpCall::new("GET", "/api/session-status/s1")).await;
    assert_eq!(one.status, StatusCode::OK);
    assert_eq!(one.json()["status"], sessions[0]["status"]);
    let missing = http(&router, HttpCall::new("GET", "/api/session-status/ghost")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["error"], "Session 'ghost' not found");

    let raw = "line\\r\\n\\x1b[A";
    let write = http(
        &router,
        post(
            "/api/write-to-session",
            serde_json::json!({ "sessionId": "s1", "text": raw }),
        ),
    )
    .await;
    assert_eq!(
        write.json(),
        serde_json::json!({ "success": true, "sessionId": "s1" })
    );
    assert_eq!(
        backend.writes(),
        vec![("s1".to_string(), decode_terminal_escapes(raw))]
    );

    let submit = http(
        &router,
        post(
            "/api/submit-to-session",
            serde_json::json!({ "sessionId": "s1", "text": "go" }),
        ),
    )
    .await;
    assert_eq!(
        submit.json(),
        serde_json::json!({ "success": true, "sessionId": "s1" })
    );
    assert_eq!(
        backend.submits(),
        vec![("s1".to_string(), "go".to_string())]
    );

    let kill = http(
        &router,
        post(
            "/api/kill-session",
            serde_json::json!({ "sessionId": "s1" }),
        ),
    )
    .await;
    assert_eq!(
        kill.json(),
        serde_json::json!({ "success": true, "sessionId": "s1" })
    );
}

/// ccchan：空文本 400；文本截到 240 字、时长夹在 1200–30000ms，经 UI 端口说出去。
#[tokio::test]
async fn rest_ccchan_say_normalizes_and_delivers_through_ui_port() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let router = rest_router(app.state.clone());
    let empty = http(
        &router,
        post("/api/ccchan/say", serde_json::json!({ "text": " " })),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.json()["error"], "text is required");

    let long = "啊".repeat(300);
    let reply = http(
        &router,
        post(
            "/api/ccchan/say",
            serde_json::json!({ "text": format!(" {long} "), "durationMs": 10 }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let expected_text = "啊".repeat(240);
    assert_eq!(
        reply.json(),
        serde_json::json!({ "success": true, "text": expected_text, "durationMs": 1200 })
    );
    assert_eq!(
        app.ui.ccchan_says.lock().unwrap().clone(),
        vec![(expected_text, 1200)]
    );

    app.ui.fail_emits("tray gone");
    let failed = http(
        &router,
        post("/api/ccchan/say", serde_json::json!({ "text": "hi" })),
    )
    .await;
    assert_eq!(failed.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        failed.json()["error"],
        "Failed to deliver ccchan message: tray gone"
    );
}

/// hook-event 驱动真实状态机：响应带 from/to；未知事件 400 且不动状态机；
/// `prompt-before` 把用户输入落库并推 `session-last-prompt`；接上通知 listener 后，
/// turn-end 经状态回写 + 通知端口走完一整轮。
#[tokio::test]
async fn rest_hook_event_drives_state_machine_and_listeners() {
    let backend = Arc::new(DirectiveTestBackend::default());
    let app = app_with(backend.clone());
    subscribe_status_notification_listener(
        &app.state,
        app.turn_notify.clone(),
        Arc::new(|timer| {
            tokio::spawn(timer);
        }),
    );
    app.state
        .launch_history_service
        .add_with_pty_session(
            "l1", "repo", "/repo", "pty-1", "claude", "local", None, None, None, None, None, None,
            None, None, None, None,
        )
        .unwrap();
    let router = rest_router(app.state.clone());

    let unknown = http(
        &router,
        post(
            "/api/hook-event",
            serde_json::json!({ "ccPaneEvent": "nope", "ptySessionId": "pty-1" }),
        ),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.json()["error"], "unknown cc-pane event: nope");
    assert!(app.state.session_state_machine.snapshot("pty-1").is_none());

    let prompt = http(
        &router,
        post(
            "/api/hook-event",
            serde_json::json!({
                "ccPaneEvent": "prompt-before",
                "ptySessionId": "pty-1",
                "payload": { "prompt": "fix the bug" },
            }),
        ),
    )
    .await;
    assert_eq!(prompt.status, StatusCode::OK, "{}", prompt.body);
    let snapshot = app.state.session_state_machine.snapshot("pty-1").unwrap();
    assert_eq!(
        prompt.json(),
        serde_json::json!({
            "success": true,
            "ptySessionId": "pty-1",
            "from": SessionStatus::Initializing,
            "to": snapshot.status,
        })
    );
    assert!(snapshot.status.is_busy());
    let last_prompts: Vec<_> = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::SESSION_LAST_PROMPT)
        .collect();
    assert_eq!(last_prompts.len(), 1);
    assert_eq!(
        last_prompts[0].payload(),
        serde_json::json!({ "ptySessionId": "pty-1", "prompt": "fix the bug" })
    );
    let record = app
        .state
        .launch_history_service
        .find_by_pty_session_id("pty-1")
        .unwrap()
        .unwrap();
    assert_eq!(record.last_prompt.as_deref(), Some("fix the bug"));

    // 后台任务通知走同一个 hook，但不是用户说的：不推送、不盖掉上一句
    let notice = http(
        &router,
        post(
            "/api/hook-event",
            serde_json::json!({
                "ccPaneEvent": "prompt-before",
                "ptySessionId": "pty-1",
                "payload": { "prompt": "<task-notification>\n<task-id>b1</task-id>" },
            }),
        ),
    )
    .await;
    assert_eq!(notice.status, StatusCode::OK, "{}", notice.body);
    let pushed = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::SESSION_LAST_PROMPT)
        .count();
    assert_eq!(pushed, 1);
    let record = app
        .state
        .launch_history_service
        .find_by_pty_session_id("pty-1")
        .unwrap()
        .unwrap();
    assert_eq!(record.last_prompt.as_deref(), Some("fix the bug"));

    let turn_end = http(
        &router,
        post(
            "/api/hook-event",
            serde_json::json!({
                "ccPaneEvent": "turn-end",
                "ptySessionId": "pty-1",
                "payload": { "last_assistant_message": "**已修好**" },
            }),
        ),
    )
    .await;
    assert_eq!(
        turn_end.json()["to"],
        serde_json::json!(SessionStatus::Idle)
    );
    let exchange = cc_panes_orchestrator::service::session_exchange::session_exchanges(
        &app.state,
        vec!["pty-1".into(), "nope".into()],
        200,
    )
    .await;
    assert_eq!(
        exchange,
        vec![
            cc_panes_orchestrator::service::session_exchange::SessionExchange {
                last_prompt: Some("fix the bug".into()),
                last_reply: Some("已修好".into()),
            },
            cc_panes_orchestrator::service::session_exchange::SessionExchange::default(),
        ]
    );
    let writes: Vec<SessionStatus> = backend
        .hook_status_writes
        .lock()
        .unwrap()
        .iter()
        .map(|write| write.status)
        .collect();
    assert_eq!(writes, vec![snapshot.status, SessionStatus::Idle]);
    assert!(app.notifier.calls.lock().unwrap().iter().any(
        |call| matches!(call, NotifierCall::TurnEnd { session_id, .. } if session_id == "pty-1")
    ));
}

/// hook-event 每次请求现查 `HeavyCommandRecorder`；`SessionIndexService` 只在 payload 带
/// `transcript_path` 时才查。路由构造期只解析 McpHubService。
#[tokio::test]
async fn rest_hook_event_resolves_late_services_per_request() {
    let log = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let mut late = empty_late_services();
    late.heavy_command_recorder = {
        let log = log.clone();
        ports::Late::new(move || {
            log.lock().unwrap().push("recorder");
            None
        })
    };
    late.session_index = {
        let log = log.clone();
        ports::Late::new(move || {
            log.lock().unwrap().push("index");
            None
        })
    };
    let app = AppState::for_test_with_late_services(
        Arc::new(DirectiveTestBackend::default()),
        late,
        empty_desktop_late_services(),
    );
    let router = rest_router(app.state.clone());
    assert!(log.lock().unwrap().is_empty());

    for payload in [
        serde_json::json!({}),
        serde_json::json!({ "transcript_path": "/tmp/t.jsonl" }),
    ] {
        let reply = http(
            &router,
            post(
                "/api/hook-event",
                serde_json::json!({
                    "ccPaneEvent": "tool-before",
                    "ptySessionId": "pty-1",
                    "payload": payload,
                }),
            ),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK);
    }
    assert_eq!(
        log.lock().unwrap().clone(),
        vec!["recorder", "recorder", "index"]
    );
}

/// 权限请求：会话不在 launch_history 里（不是编排启动的）一律 204，交回 CLI 自己处理。
#[tokio::test]
async fn rest_task_queue_permission_unknown_session_is_no_content() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let router = rest_router(app.state.clone());
    let reply = http(
        &router,
        post(
            "/api/task-queue/permission-request",
            serde_json::json!({ "ptySessionId": "ghost", "payload": { "tool_name": "Bash" } }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(reply.body.is_empty());
}

/// session-started 绑定 resume id 并推 `history-updated`；identity-cleared 只清掉与旧 id
/// 匹配的身份（CAS），不匹配时不清也不推；必填字段空白 400。
#[tokio::test]
async fn rest_session_identity_lifecycle_updates_history_and_emits() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let record_id = app
        .state
        .launch_history_service
        .add_with_pty_session(
            "l1", "repo", "/repo", "pty-1", "claude", "local", None, None, None, None, None, None,
            None, None, None, None,
        )
        .unwrap();
    let router = rest_router(app.state.clone());
    let started = |launch_id: &str| {
        serde_json::json!({
            "launchId": launch_id, "ptySessionId": "pty-1", "resumeSessionId": "resume-1",
            "cliTool": "claude", "runtimeKind": "local",
        })
    };

    let ghost = http(
        &router,
        post("/api/terminal/session-started", started("ghost")),
    )
    .await;
    assert_eq!(ghost.status, StatusCode::NOT_FOUND);
    assert_eq!(ghost.json()["error"], "Launch 'ghost' not found");

    let ok = http(
        &router,
        post("/api/terminal/session-started", started("l1")),
    )
    .await;
    assert_eq!(
        ok.json(),
        serde_json::json!({ "success": true, "recordId": record_id })
    );
    let record = app
        .state
        .launch_history_service
        .find_by_launch_id("l1")
        .unwrap()
        .unwrap();
    assert_eq!(record.resume_session_id.as_deref(), Some("resume-1"));
    let history = |app: &TestApp| -> Vec<serde_json::Value> {
        app.ui
            .emitted()
            .into_iter()
            .filter(|emit| emit.event == events::HISTORY_UPDATED)
            .map(|emit| emit.payload())
            .collect()
    };
    assert_eq!(history(&app).len(), 1);
    assert_eq!(history(&app)[0]["source"], "session-started");

    let cleared = |old: &str| serde_json::json!({ "launchId": "l1", "ptySessionId": "pty-1", "oldResumeSessionId": old });
    let blank = http(
        &router,
        post("/api/terminal/session-identity-cleared", cleared(" ")),
    )
    .await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        blank.json()["error"],
        "launchId, ptySessionId and oldResumeSessionId are required"
    );
    let stale = http(
        &router,
        post("/api/terminal/session-identity-cleared", cleared("other")),
    )
    .await;
    assert_eq!(
        stale.json(),
        serde_json::json!({ "success": true, "cleared": false })
    );
    assert_eq!(history(&app).len(), 1, "没清就不推");
    let matched = http(
        &router,
        post(
            "/api/terminal/session-identity-cleared",
            cleared("resume-1"),
        ),
    )
    .await;
    assert_eq!(
        matched.json(),
        serde_json::json!({ "success": true, "cleared": true })
    );
    assert_eq!(history(&app).len(), 2);
    assert_eq!(history(&app)[1]["source"], "session-clear");
}

/// session-started 遇到已有 manual 身份：来源优先级在仓库层裁决（hook 不覆盖 manual），
/// `history-updated` 广播落库后的 manual 值，而不是请求里的 hook 值。
#[tokio::test]
async fn rest_session_started_keeps_manual_identity_and_broadcasts_stored_values() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let history = &app.state.launch_history_service;
    let record_id = history
        .add_with_pty_session(
            "l1", "repo", "/repo", "pty-1", "claude", "local", None, None, None, None, None, None,
            None, None, None, None,
        )
        .unwrap();
    history
        .update_session_id(record_id, "manual-resume")
        .unwrap();
    history.update_resume_source(record_id, "manual").unwrap();
    let router = rest_router(app.state.clone());

    let reply = http(
        &router,
        post(
            "/api/terminal/session-started",
            serde_json::json!({
                "launchId": "l1", "ptySessionId": "pty-1", "resumeSessionId": "hook-resume",
                "cliTool": "claude", "runtimeKind": "local",
            }),
        ),
    )
    .await;
    assert_eq!(
        reply.json(),
        serde_json::json!({ "success": true, "recordId": record_id })
    );
    let record = history.find_by_launch_id("l1").unwrap().unwrap();
    assert_eq!(record.resume_session_id.as_deref(), Some("manual-resume"));
    let emitted: Vec<serde_json::Value> = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::HISTORY_UPDATED)
        .map(|emit| emit.payload())
        .collect();
    assert_eq!(
        emitted,
        vec![serde_json::json!({
            "source": "session-started",
            "recordId": record_id,
            "launchId": "l1",
            "ptySessionId": "pty-1",
            "resumeSessionId": "manual-resume",
            "resumeSource": "manual",
        })]
    );
}

/// memory recall：projectPath 去空白后必填；结果形状固定为 context / ids / count。
#[tokio::test]
async fn rest_memory_recall_requires_project_path_and_returns_injection_shape() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let router = rest_router(app.state.clone());
    let blank = http(
        &router,
        post(
            "/api/memory/recall",
            serde_json::json!({ "projectPath": "  " }),
        ),
    )
    .await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(blank.json()["error"], "projectPath is required");

    let ok = http(
        &router,
        post(
            "/api/memory/recall",
            serde_json::json!({ "projectPath": "/repo", "altProjectPath": " /repo " }),
        ),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
    let body = ok.json();
    assert_eq!(body["ids"], serde_json::json!([]));
    assert_eq!(body["count"], 0);
    assert!(body.get("context").is_some());
}

/// plan-as-memory：tag 落 plan 档案 + 双写一条项目记忆（重复 tag 更新同一条）并推
/// `plan-recorded`；recent / search 查得到；archive 之后 recent 不再返回。
#[tokio::test]
async fn rest_plan_routes_record_recall_and_archive() {
    let app = app_with(Arc::new(DirectiveTestBackend::default()));
    let router = rest_router(app.state.clone());
    let tag_body = |intent: &str| {
        serde_json::json!({
            "projectPath": "/repo",
            "planPath": "/repo/plan.md",
            "archivedPath": "/archive/plan.md",
            "tag": { "intent": intent, "tags": ["refactor"], "risk": "high" },
        })
    };

    let first = http(
        &router,
        post("/api/plan/tag", tag_body("split orchestrator")),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    let plan_id = first.json()["planId"].as_i64().unwrap();
    assert_eq!(first.json()["success"], true);
    let recorded: Vec<_> = app
        .ui
        .emitted()
        .into_iter()
        .filter(|emit| emit.event == events::PLAN_RECORDED)
        .map(|emit| emit.payload())
        .collect();
    assert_eq!(
        recorded,
        vec![serde_json::json!({ "planId": plan_id, "archivedPath": "/archive/plan.md" })]
    );

    let memories = |app: &TestApp| {
        app.state
            .memory_service
            .search(MemoryQuery {
                project_path: Some("/repo".to_string()),
                tags: Some(vec![format!("plan-id:{plan_id}")]),
                ..Default::default()
            })
            .unwrap()
            .items
    };
    let stored = memories(&app);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].title, "Plan: split orchestrator");
    assert_eq!(stored[0].importance, 5);

    let again = http(&router, post("/api/plan/tag", tag_body("split it again"))).await;
    assert_eq!(again.json()["planId"], plan_id);
    let stored = memories(&app);
    assert_eq!(stored.len(), 1, "同一 plan 只更新不新增");
    assert_eq!(stored[0].title, "Plan: split it again");

    let recent = http(
        &router,
        HttpCall::new("GET", "/api/plan/recent?projectPath=/repo&limit=50"),
    )
    .await;
    assert_eq!(recent.status, StatusCode::OK);
    assert_eq!(recent.json()["plans"].as_array().unwrap().len(), 1);

    let search = http(
        &router,
        post(
            "/api/plan/search",
            serde_json::json!({ "sessionId": "s1", "projectPath": "/repo", "keyword": "again" }),
        ),
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(search.json()["plans"].is_array());

    let archive = http(
        &router,
        post(
            "/api/plan/archive",
            serde_json::json!({ "id": plan_id, "archived": true }),
        ),
    )
    .await;
    assert_eq!(archive.json(), serde_json::json!({ "success": true }));
    let recent = http(
        &router,
        HttpCall::new("GET", "/api/plan/recent?projectPath=/repo"),
    )
    .await;
    assert_eq!(recent.json()["plans"], serde_json::json!([]));
}
