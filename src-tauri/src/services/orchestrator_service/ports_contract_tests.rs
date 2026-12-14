//! `ports` 的事件契约、通知端口与 `LateServices` 测试（往返协议与请求关联见 `ports_tests.rs`）。
use super::super::github_tools::{confirm_merge_with_user, GhMergeConfirmEvent};
use super::super::test_support::*;
use super::*;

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
    let ui = Arc::new(RecordingUi::new());
    // workflow-changed 由 core 驱动器经 EventEmitter 发出，桌面适配到 UI 端口。
    workflow_tools::ui_event_emitter(ui.clone())
        .emit(
            cc_panes_core::services::workflow_driver::WORKFLOW_CHANGED_EVENT,
            serde_json::json!({ "id": "wf-1" }),
        )
        .unwrap();
    emit_last_prompt(ui.as_ref(), "pty-1", "hello");
    bot_tools::emit_bots_changed(ui.as_ref());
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
            &session_started_history_payload(5_i64, &started, "r", Some("hook")),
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
        session_started_history_payload(5, &started, "r", Some("hook")),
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

#[test]
fn session_started_payload_broadcasts_stored_identity_not_request() {
    // hook 上报 "r"，但库里保留了更高优先级的 manual 身份 "m"：广播必须与落库值一致。
    let started: SessionStartedRequest = serde_json::from_value(serde_json::json!({
        "launchId": "l", "ptySessionId": "p", "resumeSessionId": "r",
        "cliTool": "antigravity", "runtimeKind": "local"
    }))
    .unwrap();
    assert_eq!(
        session_started_history_payload(7, &started, "m", Some("manual")),
        serde_json::json!({
            "source": "session-started", "recordId": 7, "launchId": "l",
            "ptySessionId": "p", "resumeSessionId": "m", "resumeSource": "manual"
        })
    );
}

/// 端口视图（docs/123 S6 第二片）：`erased` 不缓存，每次 `get` 只现查一次内层解析器，
/// 拿到的就是托管的同一个对象。
#[test]
fn erased_late_service_resolves_through_inner_every_call() {
    trait Named: Send + Sync {
        fn name(&self) -> String;
    }
    impl Named for String {
        fn name(&self) -> String {
            self.clone()
        }
    }
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = count.clone();
    let (slot, _) = slot::<String>();
    let inner_slot = slot.clone();
    let late: Late<String> = Late::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        inner_slot.lock().unwrap().clone()
    });
    let erased: Late<dyn Named> = late.erased(|value| value as Arc<dyn Named>);
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "构造不解析"
    );
    assert!(erased.get().is_none());
    let shared = Arc::new("bot".to_string());
    *slot.lock().unwrap() = Some(shared.clone());
    let got = erased.get().expect("registered");
    assert_eq!(got.name(), "bot");
    assert_eq!(
        Arc::as_ptr(&got) as *const u8,
        Arc::as_ptr(&shared) as *const u8,
        "同一个托管对象"
    );
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// 桌面专属解析器挂在 `AppState.host` 上：`for_test` 放的那一份取得到；没放（非桌面宿主）
/// 时 `DesktopLateServices::of` 为 `None`，Bot / Mesh 工具按「服务未就绪」回错。
#[tokio::test]
async fn desktop_late_services_live_in_host_extensions() {
    let app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    let desktop = ports::DesktopLateServices::of(&app.state).expect("for_test installs it");
    assert!(desktop.bots.get().is_none());

    let mut state = app.state.clone();
    state.host = cc_panes_orchestrator::host_ports::HostExtensions::new();
    assert!(ports::DesktopLateServices::of(&state).is_none());
    let reply = super::super::bot_tools::get_bot(
        &state,
        serde_json::from_value(serde_json::json!({"bot": "x"})).unwrap(),
    );
    assert!(reply.contains("BOT_SERVICE_UNAVAILABLE"), "{reply}");
    let reply = super::super::mesh_tools::list_contacts(
        &state,
        serde_json::from_value(serde_json::json!({})).unwrap(),
    )
    .await;
    assert!(reply.contains("ACP_HOST_UNAVAILABLE"), "{reply}");
}

/// 晚注册（正向）：桌面 Bot / Mesh 解析器在 `AppState` 建好之后才拿到服务，下一次工具调用
/// 就能用上——`host` 里存的是解析器，不是解析结果。
///
/// Bot：注册前 `BOT_SERVICE_UNAVAILABLE`；注册并存一个 Bot 后，同一个 handler 的 `get_bot`
/// 返回它。Mesh：`BotMeshService::new` 需要 `AppHandle`，单测造不出实例，这里只锁「每次调用
/// 都经 `host` 里那份解析器现查」（注册后的成功路径与 Bot 同一套 `Late` 机制）。
#[tokio::test]
async fn desktop_bot_and_mesh_resolve_after_late_registration() {
    use crate::services::{AcpChatService, BotService};

    let bots: LateSlot<BotService> = LateSlot::default();
    let mesh: LateSlot<crate::services::BotMeshService> = LateSlot::default();
    let desktop = ports::DesktopLateServices {
        bots: bots.late(),
        bot_mesh: mesh.late(),
        heavy_job_gate: ports::Late::new(|| None),
    };
    let app = AppState::for_test_with_late_services(
        Arc::new(DirectiveTestBackend::default()),
        empty_late_services(),
        desktop,
    );
    assert_eq!(bots.resolutions() + mesh.resolutions(), 0, "构造不解析");
    let handler = app.state.clone();
    let get_bot = |bot: &str| -> super::super::bot_tools::McpGetBotParams {
        serde_json::from_value(serde_json::json!({ "bot": bot })).unwrap()
    };

    let before = super::super::bot_tools::get_bot(&handler, get_bot("helper"));
    assert!(before.contains("BOT_SERVICE_UNAVAILABLE"), "{before}");
    assert_eq!(bots.resolutions(), 1);

    let temp = tempfile::tempdir().unwrap();
    let service = Arc::new(BotService::new(
        temp.path().join("bots"),
        Arc::new(AcpChatService::new(temp.path().join("agent-chats"))),
        Arc::new(AppPaths::new(Some(
            temp.path().to_string_lossy().into_owned(),
        ))),
    ));
    let draft = super::super::bot_tools::create_draft(
        serde_json::from_value(serde_json::json!({ "name": "helper", "engineId": "claude" }))
            .unwrap(),
    )
    .unwrap();
    let saved = service.save(draft).await.expect("save bot");
    bots.register(service);

    let after: serde_json::Value = serde_json::from_str(&super::super::bot_tools::get_bot(
        &handler,
        get_bot("helper"),
    ))
    .expect("json");
    assert_eq!(after["botId"], saved.id.as_str());
    assert_eq!(after["name"], "helper");
    assert_eq!(bots.resolutions(), 2, "每次调用现查");

    for expected in 1..=2 {
        let reply = super::super::mesh_tools::list_contacts(
            &handler,
            serde_json::from_value(serde_json::json!({})).unwrap(),
        )
        .await;
        assert!(reply.contains("ACP_HOST_UNAVAILABLE"), "{reply}");
        assert_eq!(
            mesh.resolutions(),
            expected,
            "Mesh 每次调用经 host 里的解析器现查"
        );
    }
}
