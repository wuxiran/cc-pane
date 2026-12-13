//! 1.14 前置：dispatch_task / launch_task 工具入口的特征测试（真实 `McpToolHandler` +
//! `AppState::for_test`）。覆盖持久化派发的回执形状与 TaskBinding 状态写入、带父任务时的
//! pipe 事件序列与 worker 守则、建会话失败的回写、校验失败不留痕，以及 MCP launch_task
//! 与 REST launch-task 的响应差异（REST 一侧见 transport/rest_tests.rs）。
//!
//! 取消、超时回收、provenance 与晚到成功回收在 session_ports.rs 与主测试模块的
//! `launch_timeout_*` / `launch_task_*_provenance*` 里已有覆盖，这里不重复。
use super::test_support::*;
use super::*;
use crate::models::task_binding::TaskBindingQuery;
use std::sync::atomic::AtomicUsize;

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

/// 建会话一律失败（模拟 spawn 失败），记录被调用的次数。
#[derive(Default)]
pub(super) struct FailingSessionCreator {
    pub(super) calls: AtomicUsize,
}

impl SessionCreator for FailingSessionCreator {
    fn create_session(
        &self,
        _terminal: &TerminalBackendState,
        _request: CoreCreateSessionRequest,
    ) -> cc_panes_core::utils::AppResult<
        crate::services::terminal_backend_state::CreatedTerminalSession,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(cc_panes_core::utils::AppError::from("spawn boom"))
    }

    fn spawn_launch_history_backfill(
        &self,
        _launch_history_service: Arc<LaunchHistoryService>,
        _request: LaunchHistoryBackfillRequest,
    ) {
    }
}

fn params(value: serde_json::Value) -> Parameters<McpLaunchTaskParams> {
    Parameters(serde_json::from_value(value).expect("params"))
}

fn keys(value: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .unwrap_or_else(|| panic!("不是对象：{value}"))
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

fn binding_count(app: &TestApp) -> usize {
    app.state
        .task_binding_service
        .query(Default::default())
        .expect("query bindings")
        .total as usize
}

fn pipe_phases(app: &TestApp) -> Vec<String> {
    app.pipe_events
        .lock()
        .unwrap()
        .iter()
        .map(|event| event["phase"].as_str().unwrap_or("?").to_string())
        .collect()
}

/// 无父任务的 dispatch_task：建 TaskBinding → 复用 launch_task 建会话 → 绑定改 running 并挂上
/// 会话与完整派发信封（连同调用方的额外 metadata）；回执只留精简字段；不发 pipe 事件。
#[tokio::test]
async fn dispatch_task_writes_running_binding_and_returns_compact_receipt() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    let handler = McpToolHandler::new(app.state.clone());

    // bindingMetadata 是内部字段（workflow 回执用），不能从 JSON 传入，直接塞进参数。
    let mut request = params(serde_json::json!({
        "projectPath": project, "prompt": "do the thing", "cliTool": "claude",
    }));
    request.0.binding_metadata = Some(serde_json::json!({ "origin": "characterization" }));
    let output = handler.dispatch_task(request, Extensions::default()).await;
    let reply: serde_json::Value =
        serde_json::from_str(&output).unwrap_or_else(|_| panic!("dispatch 失败：{output}"));
    assert_eq!(
        keys(&reply),
        [
            "bindingId",
            "cliTool",
            "dispatchTaskId",
            "mcp",
            "notice",
            "profileId",
            "runtimeKind",
            "sessionId",
            "status",
            "taskId"
        ]
    );
    assert_eq!(reply["status"], "launching");
    assert_eq!(reply["cliTool"], "claude");
    assert_eq!(reply["runtimeKind"], "local");
    let session_id = reply["sessionId"].as_str().unwrap();
    assert_eq!(session_id, "launch-session-1");

    let binding_id = reply["bindingId"].as_str().unwrap();
    let binding = app
        .state
        .task_binding_service
        .get(binding_id)
        .unwrap()
        .expect("binding");
    assert_eq!(binding.status, TaskBindingStatus::Running);
    assert_eq!(binding.session_id.as_deref(), Some(session_id));
    let envelope = dispatch_envelope_from_binding(&binding).expect("envelope");
    assert_eq!(envelope.task_id, reply["dispatchTaskId"].as_str().unwrap());
    assert_eq!(envelope.resolved_cli_tool, "claude");
    assert_eq!(envelope.runtime_kind.as_deref(), Some("local"));
    // 调用方的额外 metadata 并进绑定 metadata。
    assert_eq!(
        binding.metadata.as_ref().unwrap()["origin"],
        "characterization"
    );

    // 只建一次会话；launch_task 那一侧的 tasks 表照常登记。
    assert_eq!(backend.creates.lock().unwrap().len(), 1);
    let task_id = reply["taskId"].as_str().unwrap();
    assert_eq!(app.state.tasks.lock().unwrap()[task_id].status, "launching");
    assert!(pipe_phases(&app).is_empty(), "没有父任务不发 pipe 事件");
}

/// 带 parentBindingId：子任务的 prompt 追加 worker 守则，pipe 事件依次 queued → flowing →
/// delivered；launch_task 带父字段时同样走持久化派发。
#[tokio::test]
async fn child_dispatch_emits_pipe_lifecycle_and_launch_task_with_parent_is_durable() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    let (leader, _) = register_directive_plan(&app.state.task_binding_service, &[]);
    // 子任务归属会向前端查 panes；立即应答，免得每次等查询超时。
    app.ui.reply_with("{\"panes\":[]}");
    // 守则让 prompt 变成多行、改走「就绪后粘贴」；终端立即就绪，免得等 10 秒超时重启。
    backend.ready.store(true, Ordering::SeqCst);
    let handler = McpToolHandler::new(app.state.clone());

    let output = handler
        .dispatch_task(
            params(serde_json::json!({
                "projectPath": project, "prompt": "child work", "cliTool": "claude",
                "parentBindingId": leader.id,
            })),
            Extensions::default(),
        )
        .await;
    let reply: serde_json::Value =
        serde_json::from_str(&output).unwrap_or_else(|_| panic!("dispatch 失败：{output}"));
    let binding_id = reply["bindingId"].as_str().unwrap().to_string();
    let binding = app
        .state
        .task_binding_service
        .get(&binding_id)
        .unwrap()
        .unwrap();
    assert_eq!(binding.parent_id.as_deref(), Some(leader.id.as_str()));
    assert_eq!(pipe_phases(&app), ["queued", "flowing", "delivered"]);
    let delivered = app.pipe_events.lock().unwrap()[2].clone();
    assert_eq!(delivered["fromBinding"], leader.id.as_str(), "{delivered}");
    assert_eq!(delivered["fromSession"], "leader-session");
    assert_eq!(delivered["toBinding"], binding_id.as_str());
    assert_eq!(delivered["toSession"], reply["sessionId"]);

    let etiquette = worker_supervision::worker_etiquette(&binding_id);
    let creates = backend.creates.lock().unwrap().clone();
    let launched_prompt = creates[0].initial_prompt.clone().unwrap_or_default();
    let submitted: Vec<String> = backend
        .submits
        .lock()
        .unwrap()
        .iter()
        .map(|(_, text)| text.clone())
        .collect();
    assert!(
        launched_prompt.contains(etiquette.trim())
            || submitted.iter().any(|text| text.contains(etiquette.trim())),
        "worker 守则必须随 prompt 送出：{launched_prompt:?} / {submitted:?}"
    );

    let before = binding_count(&app);
    let via_launch: serde_json::Value = serde_json::from_str(
        &handler
            .launch_task(
                params(serde_json::json!({
                    "projectPath": project, "prompt": "second child", "cliTool": "claude",
                    "parentBindingId": leader.id,
                })),
                Extensions::default(),
            )
            .await,
    )
    .unwrap();
    assert!(via_launch["bindingId"].is_string(), "{via_launch}");
    assert_eq!(binding_count(&app), before + 1);
}

/// 建会话失败：回执原样是 launch_task 的错误文本；绑定改 failed 并记下截断后的错误；
/// 带父任务时 pipe 事件以 failed 收尾。
#[tokio::test]
async fn dispatch_spawn_failure_marks_binding_failed_and_emits_failed_pipe_event() {
    let app = AppState::for_test(Arc::new(LaunchPromptTestBackend::default()));
    let project = registered_project(&app);
    let (leader, _) = register_directive_plan(&app.state.task_binding_service, &[]);
    // 子任务归属会向前端查 panes；立即应答，免得每次等查询超时。
    app.ui.reply_with("{\"panes\":[]}");
    let creator = Arc::new(FailingSessionCreator::default());
    let mut state = app.state.clone();
    state.session_creator = creator.clone();
    let handler = McpToolHandler::new(state);

    let output = handler
        .dispatch_task(
            params(serde_json::json!({
                "projectPath": project, "prompt": "doomed", "cliTool": "claude",
                "parentBindingId": leader.id,
            })),
            Extensions::default(),
        )
        .await;
    assert!(output.contains("spawn boom"), "{output}");
    assert!(
        serde_json::from_str::<LaunchTaskResponse>(&output).is_err(),
        "失败回执不是 LaunchTaskResponse：{output}"
    );
    assert_eq!(creator.calls.load(Ordering::SeqCst), 1);

    let children = app
        .state
        .task_binding_service
        .query(TaskBindingQuery {
            parent_id: Some(leader.id.clone()),
            ..Default::default()
        })
        .unwrap()
        .items;
    assert_eq!(children.len(), 1);
    let child = &children[0];
    assert_eq!(child.status, TaskBindingStatus::Failed);
    assert_eq!(
        child.completion_summary.as_deref(),
        Some(bounded_dispatch_error(&output).as_str())
    );
    assert_eq!(child.session_id, None);
    assert_eq!(pipe_phases(&app), ["queued", "flowing", "failed"]);
    let failed = app.pipe_events.lock().unwrap()[2].clone();
    assert!(failed.to_string().contains("spawn boom"), "{failed}");
}

/// 校验失败（项目未注册、prompt 与 resumeId 同时给）在建绑定、建会话之前返回。
#[tokio::test]
async fn dispatch_and_launch_validation_failures_leave_no_trace() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    let handler = McpToolHandler::new(app.state.clone());

    let unregistered = handler
        .dispatch_task(
            params(serde_json::json!({
                "projectPath": "D:/nowhere", "prompt": "x", "cliTool": "claude",
            })),
            Extensions::default(),
        )
        .await;
    assert_eq!(unregistered, "错误: 项目路径 'D:/nowhere' 未注册");

    let both = handler
        .launch_task(
            params(serde_json::json!({
                "projectPath": project, "prompt": "x", "resumeId": "r", "cliTool": "claude",
            })),
            Extensions::default(),
        )
        .await;
    assert!(both.starts_with("错误"), "{both}");

    let unknown_tool = handler
        .dispatch_task(
            params(serde_json::json!({
                "projectPath": project, "prompt": "x", "cliTool": "none",
            })),
            Extensions::default(),
        )
        .await;
    assert!(unknown_tool.starts_with("错误: "), "{unknown_tool}");

    assert_eq!(binding_count(&app), 0);
    assert!(backend.creates.lock().unwrap().is_empty());
    assert!(app.state.tasks.lock().unwrap().is_empty());
}

/// MCP launch_task（无父任务）不建 TaskBinding；回执字段集合与 REST launch-task 不同
/// （REST 是 runtimeKind/runtimeSource/sessionId/status/taskId，2.8 合并两份 launch 时对照）。
#[tokio::test]
async fn mcp_launch_task_receipt_differs_from_rest_and_creates_no_binding() {
    let backend = Arc::new(LaunchPromptTestBackend::default());
    let app = AppState::for_test(backend.clone());
    let project = registered_project(&app);
    let handler = McpToolHandler::new(app.state.clone());

    let output = handler
        .launch_task(
            params(serde_json::json!({
                "projectPath": project, "prompt": "hello", "cliTool": "claude",
            })),
            Extensions::default(),
        )
        .await;
    let reply: serde_json::Value =
        serde_json::from_str(&output).unwrap_or_else(|_| panic!("launch 失败：{output}"));
    assert_eq!(
        keys(&reply),
        [
            "launchId",
            "notice",
            "profileId",
            "providerAccountId",
            "providerId",
            "runtimeKind",
            "runtimeSource",
            "sessionId",
            "status",
            "taskId"
        ]
    );
    assert_eq!(binding_count(&app), 0);
    assert_eq!(backend.creates.lock().unwrap().len(), 1);
    let launch_id = reply["launchId"].as_str().expect("launchId");
    let record = app
        .state
        .launch_history_service
        .find_by_launch_id(launch_id)
        .unwrap()
        .expect("history row");
    assert_eq!(
        record.pty_session_id.as_deref(),
        reply["sessionId"].as_str()
    );
}
