//! `ports` 的单元测试（从 `ports.rs` 拆出，保持端口文件精简）。
use super::super::github_tools::{confirm_merge_with_user, GhMergeConfirmEvent};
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
    assert_eq!(events::CONFIRM_GH_MERGE, "orchestrator-confirm-gh-merge");
    assert_eq!(events::AI_PANEL_CHANGED, "ai-panel-changed");
    assert_eq!(events::STATUS_CHANGED, "orchestrator-status-changed");
    assert_eq!(events::WORKFLOW_CHANGED, "workflow-changed");
    assert_eq!(events::HISTORY_UPDATED, "history-updated");
    assert_eq!(events::PLAN_RECORDED, "plan-recorded");
    assert_eq!(events::SESSION_LAST_PROMPT, "session-last-prompt");
    assert_eq!(
        crate::services::bot_service::BOTS_CHANGED_EVENT,
        "bots-changed"
    );
    assert_eq!(events::MAIN_WINDOW, "main");
    // 旧的公开别名仍指向同一值。
    assert_eq!(ORCHESTRATOR_STATUS_CHANGED_EVENT, events::STATUS_CHANGED);
    assert_eq!(
        workflow_tools::WORKFLOW_CHANGED_EVENT,
        events::WORKFLOW_CHANGED
    );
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

// ============ P0.4 事件契约：经端口发出的各 emit 点 ============

#[test]
fn status_change_emits_snapshot_after_update() {
    let ui = RecordingUi::new();
    let status = Arc::new(Mutex::new(OrchestratorStatus::default()));
    update_orchestrator_status(&status, &ui, |current| current.mark_ready(4242));
    let emitted = ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, "orchestrator-status-changed");
    // 手写期望文本（前端 OrchestratorStatus 类型），不从同一结构体再序列化。
    assert_eq!(
        emitted[0].payload_json,
        r#"{"port":4242,"bind":null,"lifecycle":"ready","attempt":null,"lastError":null,"nextRetryAt":null}"#
    );
}

#[test]
fn status_change_emit_failure_is_swallowed() {
    let ui = RecordingUi::new();
    ui.fail_emits("boom");
    let status = Arc::new(Mutex::new(OrchestratorStatus::default()));
    update_orchestrator_status(&status, &ui, |current| current.mark_ready(1));
    assert_eq!(status.lock().unwrap().port, Some(1), "状态照常更新");
}

#[test]
fn file_events_payload_shapes() {
    let ui = RecordingUi::new();
    let dyn_ui: &dyn OrchestratorUi = &ui;
    dyn_ui
        .emit(
            events::OPEN_FOLDER,
            &OrchestratorOpenFolderEvent { path: "/p".into() },
        )
        .unwrap();
    dyn_ui
        .emit(
            events::CLOSE_FILE,
            &OrchestratorCloseFileEvent {
                file_path: "/p/a".into(),
            },
        )
        .unwrap();
    dyn_ui
        .emit(
            events::OPEN_FILE,
            &OrchestratorOpenFileEvent {
                file_path: "/p/a".into(),
                project_path: "/p".into(),
                title: "a".into(),
                caller_session_id: Some("s1".into()),
            },
        )
        .unwrap();
    let emitted = ui.emitted();
    assert_eq!(emitted[0].payload_json, r#"{"path":"/p"}"#);
    assert_eq!(emitted[1].payload_json, r#"{"filePath":"/p/a"}"#);
    assert_eq!(
        emitted[2].payload_json,
        r#"{"filePath":"/p/a","projectPath":"/p","title":"a","callerSessionId":"s1"}"#
    );
}

#[tokio::test]
async fn list_open_files_round_trip_returns_frontend_payload() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"files":["a"]}"#);
    assert_eq!(query_open_files(&ui).await, r#"{"files":["a"]}"#);
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "orchestrator-query-open-files");
    let request_id = emitted[0].payload()["requestId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(emitted[0].pending_at_emit, vec![request_id]);
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test(start_paused = true)]
async fn list_open_files_times_out_after_5s_even_if_emit_fails() {
    let ui = RecordingUi::new();
    ui.fail_emits("no webview");
    let started = tokio::time::Instant::now();
    assert_eq!(
        query_open_files(&ui).await,
        "错误: 查询超时（5秒），前端未响应"
    );
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test]
async fn list_open_files_reports_closed_channel() {
    let ui = RecordingUi::new();
    ui.drop_pending_on_emit();
    assert_eq!(query_open_files(&ui).await, "错误: 前端响应通道已关闭");
}

#[tokio::test(start_paused = true)]
async fn panes_query_keeps_old_timeout_message_and_cleans_up() {
    // message_tab / list_panes 的超时字面值钉死为 5 秒。
    assert_eq!(
        tab_messaging::PANES_QUERY_TIMEOUT,
        std::time::Duration::from_secs(5)
    );
    let ui = RecordingUi::new();
    let started = tokio::time::Instant::now();
    let result = tab_messaging::query_frontend(
        &ui,
        tab_messaging::PANES_QUERY_EVENT,
        tab_messaging::PANES_QUERY_TIMEOUT,
    )
    .await;
    assert_eq!(result, Err("错误: 查询超时（5秒），前端未响应".to_string()));
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert!(ui.pending_ids().is_empty());
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "orchestrator-query-panes");
    assert_eq!(emitted[0].pending_at_emit.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn session_enrich_panes_query_gives_up_after_2s() {
    // list_sessions / 派发方标签解析（tab_messaging 两处）用 2 秒，而不是 message_tab 的 5 秒。
    let silent = RecordingUi::new();
    let started = tokio::time::Instant::now();
    assert!(tab_messaging::query_tab_locations_for_enrich(&silent)
        .await
        .is_none());
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(2));
    assert!(silent.pending_ids().is_empty());
    assert_eq!(silent.emitted()[0].event, "orchestrator-query-panes");

    // KeepWaiting：发送失败也照等满 2 秒。
    let failing = RecordingUi::new();
    failing.fail_emits("no webview");
    let started = tokio::time::Instant::now();
    assert!(tab_messaging::query_tab_locations_for_enrich(&failing)
        .await
        .is_none());
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(2));
    assert!(failing.pending_ids().is_empty());
}

#[tokio::test]
async fn session_enrich_panes_query_parses_reply() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"layouts":[]}"#);
    let locations = tab_messaging::query_tab_locations_for_enrich(&ui).await;
    assert_eq!(locations.map(|locations| locations.len()), Some(0));
}

#[tokio::test(start_paused = true)]
async fn plan_reconcile_panes_query_aborts_on_emit_failure() {
    let ui = RecordingUi::new();
    ui.fail_emits("no webview");
    let started = tokio::time::Instant::now();
    assert!(query_frontend_panes(&ui).await.is_none());
    assert_eq!(started.elapsed(), std::time::Duration::ZERO, "不等超时");
    assert!(ui.pending_ids().is_empty());
    assert_eq!(ui.emitted()[0].event, "orchestrator-query-panes");
}

#[tokio::test(start_paused = true)]
async fn plan_reconcile_panes_query_parses_reply_and_times_out_at_5s() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"panes":[]}"#);
    assert_eq!(
        query_frontend_panes(&ui).await,
        Some(serde_json::json!({ "panes": [] }))
    );

    let silent = RecordingUi::new();
    let started = tokio::time::Instant::now();
    assert!(query_frontend_panes(&silent).await.is_none());
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert!(silent.pending_ids().is_empty());
}

fn panel() -> AiPanel {
    AiPanel {
        panel_id: "p1".into(),
        title: "T".into(),
        format: AiPanelFormat::Markdown,
        content: "c".into(),
        driver_name: "d".into(),
        updated_at: "now".into(),
    }
}

#[tokio::test]
async fn ai_panel_change_carries_delivery_id_and_reads_receipt() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"delivery":"shown"}"#);
    let (delivery, _) =
        emit_ai_panel_change_and_await_delivery(&ui, "open", &panel(), AiPanelDisplay::Dock).await;
    assert_eq!(delivery, "shown");
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "ai-panel-changed");
    let payload = emitted[0].payload();
    let delivery_id = payload["deliveryId"].as_str().unwrap().to_string();
    assert_eq!(emitted[0].pending_at_emit, vec![delivery_id]);
    assert_eq!(payload["operation"], "open");
    assert_eq!(payload["panelId"], "p1");
    assert_eq!(payload["display"], "dock");
    assert_eq!(payload["panel"]["panelId"], "p1");
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test(start_paused = true)]
async fn ai_panel_change_unknown_on_emit_failure_or_timeout() {
    let failing = RecordingUi::new();
    failing.fail_emits("x");
    let failed_at = tokio::time::Instant::now();
    let (delivery, _) =
        emit_ai_panel_change_and_await_delivery(&failing, "update", &panel(), AiPanelDisplay::Auto)
            .await;
    assert_eq!(delivery, "unknown");
    // 发送失败走 Abort：不等超时（KeepWaiting 会等满 1.5 秒）。
    assert_eq!(failed_at.elapsed(), std::time::Duration::ZERO);
    assert!(failing.pending_ids().is_empty());

    let silent = RecordingUi::new();
    let started = tokio::time::Instant::now();
    let (delivery, _) =
        emit_ai_panel_change_and_await_delivery(&silent, "open", &panel(), AiPanelDisplay::Auto)
            .await;
    assert_eq!(delivery, "unknown");
    // 字面值钉死，不复用生产常量。
    assert_eq!(started.elapsed(), std::time::Duration::from_millis(1500));
    assert!(silent.pending_ids().is_empty());
}

fn merge_event() -> GhMergeConfirmEvent {
    GhMergeConfirmEvent {
        request_id: "merge-1".into(),
        project_path: "/p".into(),
        number: 7,
        title: "t".into(),
        url: "u".into(),
        base_ref_name: "main".into(),
        head_ref_name: "f".into(),
        method: cc_panes_core::services::github_cli::MergeMethod::Squash,
    }
}

#[tokio::test]
async fn gh_merge_confirm_goes_to_main_window_with_event_request_id() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"approved":true}"#);
    assert_eq!(confirm_merge_with_user(&ui, &merge_event()).await, Ok(()));
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "orchestrator-confirm-gh-merge");
    assert_eq!(emitted[0].target.as_deref(), Some("main"));
    assert_eq!(emitted[0].pending_at_emit, vec!["merge-1".to_string()]);
    assert_eq!(
        emitted[0].payload_json,
        r#"{"requestId":"merge-1","projectPath":"/p","number":7,"title":"t","url":"u","baseRefName":"main","headRefName":"f","method":"squash"}"#
    );

    let denied = RecordingUi::new();
    denied.reply_with(r#"{"approved":false}"#);
    assert_eq!(
        confirm_merge_with_user(&denied, &merge_event()).await,
        Err("用户拒绝了合并".to_string())
    );
}

#[tokio::test(start_paused = true)]
async fn gh_merge_confirm_failure_paths_clean_up() {
    let failing = RecordingUi::new();
    failing.fail_emits("gone");
    assert_eq!(
        confirm_merge_with_user(&failing, &merge_event()).await,
        Err("无法向用户请求合并确认，已拒绝合并: gone".to_string())
    );
    assert!(failing.pending_ids().is_empty());

    let silent = RecordingUi::new();
    let started = tokio::time::Instant::now();
    assert_eq!(
        confirm_merge_with_user(&silent, &merge_event()).await,
        Err("等待用户确认超时，已拒绝合并".to_string())
    );
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(180));
    assert!(silent.pending_ids().is_empty());
}

#[test]
fn small_event_payloads() {
    let ui = RecordingUi::new();
    workflow_tools::emit_workflow_changed(&ui, "wf-1");
    emit_last_prompt(&ui, "pty-1", "hello");
    bot_tools::emit_bots_changed(&ui);
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "workflow-changed");
    assert_eq!(emitted[0].payload_json, r#"{"id":"wf-1"}"#);
    assert_eq!(emitted[1].event, "session-last-prompt");
    assert_eq!(
        emitted[1].payload_json,
        r#"{"prompt":"hello","ptySessionId":"pty-1"}"#
    );
    assert_eq!(emitted[2].event, "bots-changed");
    assert_eq!(emitted[2].payload_json, "null");
}

/// 截取 `src` 里 `signature` 开头、到下一个顶格 `}` 为止的函数体。
fn fn_body<'a>(src: &'a str, signature: &str) -> &'a str {
    let start = src.find(signature).expect("signature present");
    let rest = &src[start..];
    &rest[..rest.find("\n}\n").expect("fn end")]
}

#[test]
fn bots_changed_has_a_single_policy_shared_by_port_and_app_handle() {
    // 端口路径的输出与直接走共享策略完全一致。
    let via_port = RecordingUi::new();
    bot_tools::emit_bots_changed(&via_port);
    let direct = RecordingUi::new();
    let direct_ui: &dyn OrchestratorUi = &direct;
    crate::services::bot_service::emit_changed_via(|event, payload| direct_ui.emit(event, payload));
    let (a, b) = (via_port.emitted(), direct.emitted());
    assert_eq!(a.len(), 1);
    assert_eq!(b.len(), 1);
    assert_eq!(
        (&a[0].event, &a[0].target, &a[0].payload_json),
        (&b[0].event, &b[0].target, &b[0].payload_json)
    );
    assert_eq!(a[0].event, "bots-changed");
    assert_eq!(a[0].target, None, "广播，不定向");
    assert_eq!(a[0].payload_json, "null");

    // 发送错误被吞掉。
    let failing = RecordingUi::new();
    failing.fail_emits("gone");
    bot_tools::emit_bots_changed(&failing);
    assert_eq!(failing.emitted().len(), 1);

    // 两条路径都委托给同一个 `emit_changed_via`，门控不在别处复刻。
    let port_body = fn_body(
        include_str!("bot_tools.rs"),
        "pub(super) fn emit_bots_changed(",
    );
    assert!(
        port_body.contains("bot_service::emit_changed_via("),
        "{port_body}"
    );
    assert!(!port_body.contains("webview_emits_allowed"), "{port_body}");
    let app_body = fn_body(include_str!("../bot_service.rs"), "pub fn emit_changed(");
    assert!(app_body.contains("emit_changed_via("), "{app_body}");
    assert!(!app_body.contains("webview_emits_allowed"), "{app_body}");
}

#[test]
fn plan_recorded_payload_contract() {
    let ui = RecordingUi::new();
    (&ui as &dyn OrchestratorUi)
        .emit(
            events::PLAN_RECORDED,
            &plan_recorded_payload(42, "/plans/archive/p.md"),
        )
        .unwrap();
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "plan-recorded");
    assert_eq!(emitted[0].target, None);
    assert_eq!(
        emitted[0].payload_json,
        r#"{"archivedPath":"/plans/archive/p.md","planId":42}"#
    );
}

#[test]
fn ai_panel_close_event_omits_panel_and_delivery_id() {
    let ui = RecordingUi::new();
    (&ui as &dyn OrchestratorUi)
        .emit(
            events::AI_PANEL_CHANGED,
            &ai_panel_closed_event("p1".into()),
        )
        .unwrap();
    let emitted = ui.emitted();
    assert_eq!(emitted[0].event, "ai-panel-changed");
    assert_eq!(emitted[0].target, None);
    assert_eq!(
        emitted[0].payload_json,
        r#"{"operation":"close","panelId":"p1","display":"auto"}"#
    );
    assert!(ui.pending_ids().is_empty(), "close 不等回执");
}

#[test]
fn history_updated_emitted_json_text() {
    // 经端口发出的原始 JSON 文本（serde_json 未开 preserve_order：键按字典序）。
    let started: SessionStartedRequest = serde_json::from_value(serde_json::json!({
        "launchId": "l", "ptySessionId": "p", "resumeSessionId": "r",
        "cliTool": "claude", "runtimeKind": "local"
    }))
    .unwrap();
    let cleared: SessionIdentityClearedRequest = serde_json::from_value(serde_json::json!({
        "launchId": "l", "ptySessionId": "p", "oldResumeSessionId": "o"
    }))
    .unwrap();
    let ui = RecordingUi::new();
    let dyn_ui: &dyn OrchestratorUi = &ui;
    dyn_ui
        .emit(
            events::HISTORY_UPDATED,
            &session_started_history_payload(5_i64, &started),
        )
        .unwrap();
    dyn_ui
        .emit(
            events::HISTORY_UPDATED,
            &session_identity_cleared_history_payload(6_i64, &cleared),
        )
        .unwrap();
    let emitted = ui.emitted();
    assert!(emitted
        .iter()
        .all(|e| e.event == "history-updated" && e.target.is_none()));
    assert_eq!(
        emitted[0].payload_json,
        r#"{"launchId":"l","ptySessionId":"p","recordId":5,"resumeSessionId":"r","resumeSource":"hook","source":"session-started"}"#
    );
    assert_eq!(
        emitted[1].payload_json,
        r#"{"launchId":"l","oldResumeSessionId":"o","ptySessionId":"p","recordId":6,"resumeSessionId":null,"source":"session-clear"}"#
    );
}

#[test]
fn history_updated_payloads() {
    let started: SessionStartedRequest = serde_json::from_value(serde_json::json!({
        "launchId": "l", "ptySessionId": "p", "resumeSessionId": "r",
        "cliTool": "claude", "runtimeKind": "local"
    }))
    .unwrap();
    assert_eq!(
        session_started_history_payload(5, &started),
        serde_json::json!({
            "source": "session-started", "recordId": 5, "launchId": "l",
            "ptySessionId": "p", "resumeSessionId": "r", "resumeSource": "hook"
        })
    );
    let cleared: SessionIdentityClearedRequest = serde_json::from_value(serde_json::json!({
        "launchId": "l", "ptySessionId": "p", "oldResumeSessionId": "o"
    }))
    .unwrap();
    assert_eq!(
        session_identity_cleared_history_payload(5, &cleared),
        serde_json::json!({
            "source": "session-clear", "recordId": 5, "launchId": "l",
            "ptySessionId": "p", "oldResumeSessionId": "o", "resumeSessionId": null
        })
    );
}

#[test]
fn ccchan_say_goes_through_port_with_normalized_text() {
    let ui = RecordingUi::new();
    let result = emit_ccchan_say(&ui, "  hi  ", None).unwrap();
    assert_eq!(
        result,
        serde_json::json!({ "success": true, "text": "hi", "durationMs": 5_400 })
    );
    assert_eq!(
        *ui.ccchan_says.lock().unwrap(),
        vec![("hi".to_string(), 5_400)]
    );

    let failing = RecordingUi::new();
    failing.fail_emits("window gone");
    assert_eq!(
        emit_ccchan_say(&failing, "hi", Some(1)),
        Err("Failed to deliver ccchan message: window gone".to_string())
    );
    assert!(emit_ccchan_say(&failing, "   ", None).is_err());
}

// ============ OrchestratorNotifier（2.2） ============

fn notification(source: Option<&str>) -> NotificationRequest {
    let mut value = serde_json::json!({ "kind": "turn_end", "title": "done" });
    if let Some(source) = source {
        value["source"] = serde_json::Value::from(source);
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn mcp_trigger_defaults_source_to_mcp_and_keeps_explicit_source() {
    let notifier = RecordingNotifier::default();
    assert_eq!(
        mcp_trigger_notification(&notifier, notification(None)),
        r#"{"sent":true,"skipped":false,"reason":null}"#
    );
    mcp_trigger_notification(&notifier, notification(Some("codex")));
    assert_eq!(
        *notifier.calls.lock().unwrap(),
        vec![
            NotifierCall::Trigger {
                kind: "turn_end".into(),
                source: Some("mcp".into())
            },
            NotifierCall::Trigger {
                kind: "turn_end".into(),
                source: Some("codex".into())
            },
        ]
    );
}

#[test]
fn mcp_trigger_returns_error_text() {
    let notifier = RecordingNotifier::default();
    *notifier.trigger_error.lock().unwrap() = Some("title is required".into());
    assert_eq!(
        mcp_trigger_notification(&notifier, notification(None)),
        "错误: title is required"
    );
}

fn rest_request(source: Option<&str>) -> TriggerNotificationRequest {
    let mut value = serde_json::json!({ "kind": "turn_end", "title": "done" });
    if let Some(source) = source {
        value["source"] = serde_json::Value::from(source);
    }
    serde_json::from_value(value).unwrap()
}

#[test]
fn rest_trigger_defaults_source_to_api_and_propagates_error() {
    // 走 REST handler 实际调用的 `rest_trigger_notification`，默认值不由测试传入。
    let notifier = RecordingNotifier::default();
    let result = rest_trigger_notification(&notifier, rest_request(None)).unwrap();
    assert!(result.sent);
    *notifier.trigger_error.lock().unwrap() = Some("bad".into());
    assert_eq!(
        rest_trigger_notification(&notifier, rest_request(Some("hook"))).unwrap_err(),
        "bad"
    );
    assert_eq!(
        *notifier.calls.lock().unwrap(),
        vec![
            NotifierCall::Trigger {
                kind: "turn_end".into(),
                source: Some("api".into())
            },
            NotifierCall::Trigger {
                kind: "turn_end".into(),
                source: Some("hook".into())
            },
        ]
    );
}

// ============ LateServices（2.3） ============

/// 模拟 Tauri 托管表：`manage` 之前查不到，之后查得到。
fn slot<T: Send + Sync + 'static>() -> (Arc<Mutex<Option<Arc<T>>>>, Late<T>) {
    let slot: Arc<Mutex<Option<Arc<T>>>> = Arc::new(Mutex::new(None));
    let calls = slot.clone();
    (slot, Late::new(move || calls.lock().unwrap().clone()))
}

#[test]
fn late_service_resolves_after_later_registration() {
    let (slot, late) = slot::<String>();
    assert!(late.get().is_none(), "尚未注册");
    let cloned = late.clone();
    *slot.lock().unwrap() = Some(Arc::new("hub".to_string()));
    // 之前的 None 没被缓存；克隆出去的解析器（如 listener 闭包里那份）也看得到。
    assert_eq!(late.get().as_deref().map(String::as_str), Some("hub"));
    assert_eq!(cloned.get().as_deref().map(String::as_str), Some("hub"));
}

#[test]
fn late_service_persistently_missing_resolves_every_call() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = count.clone();
    let late: Late<String> = Late::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    });
    // 构造时不解析。
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
    for _ in 0..3 {
        assert!(late.get().is_none());
    }
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        3,
        "每次现查"
    );
}

#[test]
fn late_service_fallback_is_per_call_and_not_cached() {
    // McpHubService / CursorBridgeHub / HeavyJobGateState 的调用点模式：
    // `late.get().unwrap_or_else(|| 自建)`。缺失时的自建品不能顶替之后注册的正品。
    let (slot, late) = slot::<String>();
    let first = late.get().unwrap_or_else(|| Arc::new("fallback".into()));
    assert_eq!(first.as_str(), "fallback");
    let shared = Arc::new("managed".to_string());
    *slot.lock().unwrap() = Some(shared.clone());
    let second = late.get().unwrap_or_else(|| Arc::new("fallback".into()));
    assert!(Arc::ptr_eq(&second, &shared), "注册后拿到托管的同一份");
    // 注销（理论上不会发生）后又回到回退，而不是记住上次的值。
    *slot.lock().unwrap() = None;
    assert!(late.get().is_none());
}
