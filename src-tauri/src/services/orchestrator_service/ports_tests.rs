//! `ports` 的往返协议、请求关联与 emit 基础测试（事件契约等见 `ports_contract_tests.rs`）。
use super::super::test_support::*;
use super::*;

fn query(event: &'static str, on_emit_error: OnEmitError) -> FrontendQuery<'static> {
    FrontendQuery {
        event,
        target: None,
        request_id: "req-1".to_string(),
        timeout: std::time::Duration::from_secs(5),
        on_emit_error,
    }
}

fn payload() -> OrchestratorQueryEvent {
    OrchestratorQueryEvent {
        request_id: "req-1".to_string(),
    }
}

#[test]
fn event_names_are_the_frontend_contract() {
    // 前端 `listen(...)` 的字面量；改名 = 静默断链。
    assert_eq!(events::LAUNCH_TASK, "orchestrator-launch-task");
    assert_eq!(events::OPEN_FOLDER, "orchestrator-open-folder");
    assert_eq!(events::OPEN_FILE, "orchestrator-open-file");
    assert_eq!(events::CLOSE_FILE, "orchestrator-close-file");
    assert_eq!(events::QUERY_OPEN_FILES, "orchestrator-query-open-files");
    assert_eq!(events::QUERY_PANES, "orchestrator-query-panes");
    assert_eq!(events::CANVAS_COMMAND, "orchestrator-canvas-command");
    assert_eq!(events::CONFIRM_GH_MERGE, "orchestrator-confirm-gh-merge");
    assert_eq!(events::AI_PANEL_CHANGED, "ai-panel-changed");
    assert_eq!(events::STATUS_CHANGED, "orchestrator-status-changed");
    assert_eq!(
        cc_panes_core::services::workflow_driver::WORKFLOW_CHANGED_EVENT,
        "workflow-changed"
    );
    assert_eq!(events::HISTORY_UPDATED, "history-updated");
    assert_eq!(events::PLAN_RECORDED, "plan-recorded");
    assert_eq!(events::SESSION_LAST_PROMPT, "session-last-prompt");
    assert_eq!(
        crate::services::bot_service::BOTS_CHANGED_EVENT,
        "bots-changed"
    );
    assert_eq!(events::OPEN_BROWSER_TAB, "orchestrator-open-browser-tab");
    assert_eq!(events::CLOSE_BROWSER_TAB, "orchestrator-close-browser-tab");
    assert_eq!(events::MAIN_WINDOW, "main");
    // 旧的公开别名仍指向同一值。
    assert_eq!(ORCHESTRATOR_STATUS_CHANGED_EVENT, events::STATUS_CHANGED);
    assert_eq!(tab_messaging::PANES_QUERY_EVENT, events::QUERY_PANES);
}

#[test]
fn emit_serializes_struct_fields_in_declaration_order() {
    let ui = RecordingUi::new();
    let dyn_ui: &dyn OrchestratorUi = &ui;
    dyn_ui
        .emit(
            events::OPEN_FILE,
            &OrchestratorOpenFileEvent {
                file_path: "/p/a.rs".into(),
                project_path: "/p".into(),
                title: "a.rs".into(),
                caller_session_id: None,
            },
        )
        .unwrap();
    let emitted = ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, events::OPEN_FILE);
    assert_eq!(emitted[0].target, None);
    // 与 Tauri `emit(&struct)` 内部 `serde_json::to_string` 的输出逐字节一致。
    assert_eq!(
        emitted[0].payload_json,
        serde_json::to_string(&OrchestratorOpenFileEvent {
            file_path: "/p/a.rs".into(),
            project_path: "/p".into(),
            title: "a.rs".into(),
            caller_session_id: None,
        })
        .unwrap()
    );
}

#[test]
fn emit_errors_match_tauri_text_and_order() {
    // 序列化失败：与 Tauri `emit(&payload)` 一样是 `tauri::Error::Json` 的文本。
    let bad: HashMap<(i32, i32), i32> = HashMap::from([((1, 2), 3)]);
    let ui = RecordingUi::new();
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let error = dyn_ui.emit(events::OPEN_FILE, &bad).unwrap_err();
    assert_eq!(error, "JSON error: key must be a string");
    assert_eq!(
        error,
        tauri::Error::from(serde_json::to_string(&bad).unwrap_err()).to_string()
    );
    assert_eq!(
        dyn_ui.emit_to(events::MAIN_WINDOW, events::OPEN_FILE, &bad),
        Err(error)
    );

    // 事件名非法时先报事件名（Tauri 先 `EventName::new` 再序列化），payload 也坏也一样。
    let illegal = "bad event!";
    let expected =
        r#"only alphanumeric, '-', '/', ':', '_' permitted for event names: "bad event!""#;
    assert_eq!(
        expected,
        tauri::Error::IllegalEventName(illegal.to_string()).to_string(),
        "手写的事件名错误文本必须与 tauri::Error 一致"
    );
    assert_eq!(dyn_ui.emit(illegal, &bad), Err(expected.to_string()));
    assert_eq!(
        dyn_ui.emit_to(events::MAIN_WINDOW, illegal, &serde_json::Value::Null),
        Err(expected.to_string())
    );
    assert!(ui.emitted().is_empty(), "两种失败都不会走到 emit_json");
}

#[tokio::test]
async fn query_registers_pending_before_emit_and_returns_reply() {
    let ui = RecordingUi::new();
    ui.reply_with("{\"files\":[]}");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let reply = dyn_ui
        .query_frontend(
            query(events::QUERY_OPEN_FILES, OnEmitError::KeepWaiting),
            &payload(),
        )
        .await
        .unwrap();
    assert_eq!(reply, "{\"files\":[]}");
    let emitted = ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, events::QUERY_OPEN_FILES);
    assert_eq!(emitted[0].payload_json, "{\"requestId\":\"req-1\"}");
    // emit 发生时 pending 里已经有这个 request_id（前端可能在 emit 返回前应答）。
    assert_eq!(emitted[0].pending_at_emit, vec!["req-1".to_string()]);
    assert!(ui.pending_ids().is_empty(), "应答后 pending 已被取走");
}

#[tokio::test(start_paused = true)]
async fn query_times_out_cleans_up_and_drops_late_reply() {
    let ui = RecordingUi::new();
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let started = tokio::time::Instant::now();
    let result = dyn_ui
        .query_frontend(
            query(events::QUERY_PANES, OnEmitError::KeepWaiting),
            &payload(),
        )
        .await;
    assert!(matches!(result, Err(FrontendQueryError::Timeout)));
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert!(ui.pending_ids().is_empty(), "超时必须清理 pending");
    // 迟到的应答找不到 pending，被静默丢弃。
    assert!(!deliver_frontend_reply(
        ui.pending_queries(),
        "req-1",
        "late".into()
    ));
}

#[tokio::test(start_paused = true)]
async fn emit_failure_keep_waiting_still_waits_full_timeout() {
    let ui = RecordingUi::new();
    ui.fail_emits("webview gone");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let started = tokio::time::Instant::now();
    let result = dyn_ui
        .query_frontend(
            query(events::QUERY_OPEN_FILES, OnEmitError::KeepWaiting),
            &payload(),
        )
        .await;
    assert!(matches!(result, Err(FrontendQueryError::Timeout)));
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test(start_paused = true)]
async fn emit_failure_abort_cleans_up_immediately() {
    let ui = RecordingUi::new();
    ui.fail_emits("webview gone");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let started = tokio::time::Instant::now();
    let mut spec = query(events::CONFIRM_GH_MERGE, OnEmitError::Abort);
    spec.target = Some(events::MAIN_WINDOW);
    let result = dyn_ui.query_frontend(spec, &payload()).await;
    match result {
        Err(FrontendQueryError::Emit(error)) => assert_eq!(error, "webview gone"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    assert!(ui.pending_ids().is_empty(), "发送失败必须清理 pending");
    let emitted = ui.emitted();
    assert_eq!(emitted[0].target.as_deref(), Some("main"));
    assert_eq!(emitted[0].pending_at_emit, vec!["req-1".to_string()]);
}

#[tokio::test]
async fn query_reports_closed_channel_when_sender_dropped() {
    let ui = RecordingUi::new();
    ui.drop_pending_on_emit();
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let result = dyn_ui
        .query_frontend(
            query(events::QUERY_PANES, OnEmitError::KeepWaiting),
            &payload(),
        )
        .await;
    assert!(matches!(result, Err(FrontendQueryError::Closed(_))));
}

#[test]
fn deliver_reply_takes_first_responder_only() {
    let pending: PendingQueryMap = Arc::new(Mutex::new(HashMap::new()));
    let (tx, mut rx) = tokio::sync::oneshot::channel::<String>();
    pending.lock().unwrap().insert("r".into(), tx);
    assert!(deliver_frontend_reply(&pending, "r", "first".into()));
    assert!(!deliver_frontend_reply(&pending, "r", "second".into()));
    assert_eq!(rx.try_recv().unwrap(), "first");
}

// ============ 请求关联：并发往返各拿各的应答（审阅 S1） ============

fn query_with_id(id: &str, timeout_ms: u64, on_emit_error: OnEmitError) -> FrontendQuery<'static> {
    FrontendQuery {
        event: events::QUERY_PANES,
        target: None,
        request_id: id.to_string(),
        timeout: std::time::Duration::from_millis(timeout_ms),
        on_emit_error,
    }
}

fn payload_for(id: &str) -> OrchestratorQueryEvent {
    OrchestratorQueryEvent {
        request_id: id.to_string(),
    }
}

/// 让出执行权直到 pending 表恰好是 `ids`（两个并发查询都已登记）。
async fn until_pending(ui: &RecordingUi, ids: &[&str]) {
    for _ in 0..1000 {
        if ui.pending_ids() == ids {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("pending never became {ids:?}: {:?}", ui.pending_ids());
}

#[tokio::test]
async fn recording_ui_auto_reply_answers_only_the_emitted_request_id() {
    let ui = RecordingUi::new();
    let (other_tx, mut other_rx) = tokio::sync::oneshot::channel::<String>();
    ui.pending_queries()
        .lock()
        .unwrap()
        .insert("other".into(), other_tx);
    ui.reply_with("mine");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let reply = dyn_ui
        .query_frontend(
            query_with_id("req-a", 5_000, OnEmitError::KeepWaiting),
            &payload_for("req-a"),
        )
        .await
        .unwrap();
    assert_eq!(reply, "mine");
    assert_eq!(ui.emitted()[0].pending_at_emit, vec!["other", "req-a"]);
    // 另一个等待中的请求没有被顺手应答。
    assert_eq!(ui.pending_ids(), vec!["other".to_string()]);
    assert!(other_rx.try_recv().is_err());
}

#[tokio::test]
async fn concurrent_queries_answered_in_reverse_order_get_their_own_data() {
    let ui = RecordingUi::new();
    let p_req_a = payload_for("req-a");
    let p_req_b = payload_for("req-b");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let first = dyn_ui.query_frontend(
        query_with_id("req-a", 5_000, OnEmitError::KeepWaiting),
        &p_req_a,
    );
    let second = dyn_ui.query_frontend(
        query_with_id("req-b", 5_000, OnEmitError::KeepWaiting),
        &p_req_b,
    );
    let frontend = async {
        until_pending(&ui, &["req-a", "req-b"]).await;
        assert!(ui.reply("req-b", "data-b"));
        assert!(ui.reply("req-a", "data-a"));
    };
    let (first, second, ()) = tokio::join!(first, second, frontend);
    assert_eq!(first.unwrap(), "data-a");
    assert_eq!(second.unwrap(), "data-b");
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test]
async fn wrong_id_and_duplicate_reply_leave_the_other_request_waiting() {
    let ui = RecordingUi::new();
    let p_req_a = payload_for("req-a");
    let p_req_b = payload_for("req-b");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let first = dyn_ui.query_frontend(
        query_with_id("req-a", 5_000, OnEmitError::KeepWaiting),
        &p_req_a,
    );
    let second = dyn_ui.query_frontend(
        query_with_id("req-b", 5_000, OnEmitError::KeepWaiting),
        &p_req_b,
    );
    let frontend = async {
        until_pending(&ui, &["req-a", "req-b"]).await;
        assert!(!ui.reply("req-zzz", "stray"), "未知 id 被丢弃");
        assert!(ui.reply("req-a", "data-a"));
        assert!(!ui.reply("req-a", "dup"), "重复应答被丢弃");
        assert_eq!(ui.pending_ids(), vec!["req-b".to_string()]);
        assert!(ui.reply("req-b", "data-b"));
    };
    let (first, second, ()) = tokio::join!(first, second, frontend);
    assert_eq!(first.unwrap(), "data-a");
    assert_eq!(second.unwrap(), "data-b");
}

#[tokio::test(start_paused = true)]
async fn one_request_timing_out_leaves_the_other_pending() {
    let ui = RecordingUi::new();
    let p_req_long = payload_for("req-long");
    let p_req_short = payload_for("req-short");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let started = tokio::time::Instant::now();
    let short = dyn_ui.query_frontend(
        query_with_id("req-short", 1_000, OnEmitError::KeepWaiting),
        &p_req_short,
    );
    let long = dyn_ui.query_frontend(
        query_with_id("req-long", 5_000, OnEmitError::KeepWaiting),
        &p_req_long,
    );
    let frontend = async {
        until_pending(&ui, &["req-long", "req-short"]).await;
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        // 短的已超时清理，长的原样还在。
        assert_eq!(ui.pending_ids(), vec!["req-long".to_string()]);
        assert!(!ui.reply("req-short", "late"));
        assert!(ui.reply("req-long", "data-long"));
    };
    let (short, long, ()) = tokio::join!(short, long, frontend);
    assert!(matches!(short, Err(FrontendQueryError::Timeout)));
    assert_eq!(long.unwrap(), "data-long");
    assert_eq!(started.elapsed(), std::time::Duration::from_millis(1_500));
}

#[tokio::test(start_paused = true)]
async fn one_request_failing_to_send_leaves_the_other_pending() {
    let ui = RecordingUi::new();
    ui.fail_emits_for("req-b", "webview gone");
    let p_req_a = payload_for("req-a");
    let p_req_b = payload_for("req-b");
    let dyn_ui: &dyn OrchestratorUi = &ui;
    let first = dyn_ui.query_frontend(
        query_with_id("req-a", 5_000, OnEmitError::KeepWaiting),
        &p_req_a,
    );
    let frontend = async {
        until_pending(&ui, &["req-a"]).await;
        let failed = dyn_ui
            .query_frontend(query_with_id("req-b", 5_000, OnEmitError::Abort), &p_req_b)
            .await;
        assert!(matches!(failed, Err(FrontendQueryError::Emit(ref e)) if e == "webview gone"));
        assert_eq!(ui.pending_ids(), vec!["req-a".to_string()]);
        assert!(ui.reply("req-a", "data-a"));
    };
    let (first, ()) = tokio::join!(first, frontend);
    assert_eq!(first.unwrap(), "data-a");
}

fn launch_event() -> OrchestratorLaunchEvent {
    OrchestratorLaunchEvent {
        task_id: "t".into(),
        session_id: "s".into(),
        project_path: "/p".into(),
        launch_cwd: None,
        project_id: "pid".into(),
        workspace_name: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: None,
        launch_profile_id: None,
        workspace_path: None,
        title: Some("T".into()),
        resume_id: None,
        pane_id: None,
        layout_id: None,
        layout_name: None,
        tab_id: Some("tab".into()),
        terminal_pane_id: Some("tp".into()),
        cli_tool: Some("claude".into()),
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
fn announce_launch_emits_launch_task_event_with_contract_keys() {
    let ui = RecordingUi::new();
    let event = launch_event();
    (&ui as &dyn OrchestratorUi)
        .announce_launch(&event)
        .unwrap();
    let emitted = ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, "orchestrator-launch-task");
    assert_eq!(emitted[0].target, None);
    // 键名与顺序（前端 OrchestratorLaunchEvent 类型）；None 的 skip 字段不出现。
    assert_eq!(
        emitted[0].payload_json,
        "{\"taskId\":\"t\",\"sessionId\":\"s\",\"projectPath\":\"/p\",\"projectId\":\"pid\",\
         \"workspaceName\":null,\"providerId\":null,\"providerSelection\":null,\
         \"workspacePath\":null,\"title\":\"T\",\"resumeId\":null,\"paneId\":null,\
         \"layoutId\":null,\"layoutName\":null,\"tabId\":\"tab\",\"terminalPaneId\":\"tp\",\
         \"cliTool\":\"claude\",\"runtimeKind\":\"local\",\"runtimeSource\":\"default\",\
         \"notice\":null,\"wsl\":null,\"ssh\":null}"
    );
}
