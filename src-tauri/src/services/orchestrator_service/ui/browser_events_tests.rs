//! 浏览器标签的前端事件经 `OrchestratorUi`（2A+2B 合并后的收尾）：
//! `orchestrator-open-browser-tab` 往返与 `orchestrator-close-browser-tab` 单发的契约与语义。
use super::super::test_support::*;
use super::*;
use crate::services::{BrowserDomSnapshot, BrowserTabInfo};
use crate::utils::{AppError, AppResult};
use std::path::{Path, PathBuf};
use std::time::Duration;

const URL: &str = "http://localhost:3000/";

/// 只实现 `contains` / `close` 的假浏览器；`close` 时记下 UI 已发出的事件数，用来断言
/// 「先关原生视图、再同步前端」。
struct CloseBrowser {
    ui: Arc<RecordingUi>,
    close_error: Option<String>,
    closed: Mutex<Vec<(String, usize)>>,
}

impl CloseBrowser {
    fn new(ui: &Arc<RecordingUi>, close_error: Option<&str>) -> Self {
        Self {
            ui: Arc::clone(ui),
            close_error: close_error.map(str::to_string),
            closed: Mutex::new(Vec::new()),
        }
    }

    fn closed(&self) -> Vec<(String, usize)> {
        self.closed.lock().unwrap().clone()
    }
}

impl BrowserControl for CloseBrowser {
    fn contains(&self, _tab_id: &str) -> bool {
        true
    }
    fn ensure_background(&self, _tab_id: &str, _url: &str) -> AppResult<bool> {
        unreachable!("frontend view always present")
    }
    fn navigate(&self, _tab_id: &str, _url: &str) -> AppResult<()> {
        unreachable!()
    }
    fn evaluate<'a>(&'a self, _tab_id: &'a str, _script: &'a str) -> BrowserFuture<'a, String> {
        unreachable!()
    }
    fn screenshot<'a>(&'a self, _tab_id: &'a str, _dir: &'a Path) -> BrowserFuture<'a, PathBuf> {
        unreachable!()
    }
    fn click<'a>(&'a self, _tab_id: &'a str, _x: f64, _y: f64) -> BrowserFuture<'a, ()> {
        unreachable!()
    }
    fn list_tabs(&self) -> AppResult<Vec<BrowserTabInfo>> {
        unreachable!()
    }
    fn snapshot<'a>(&'a self, _tab_id: &'a str) -> BrowserFuture<'a, BrowserDomSnapshot> {
        unreachable!()
    }
    fn click_element<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _element_id: u32,
    ) -> BrowserFuture<'a, ()> {
        unreachable!()
    }
    fn fill<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _element_id: u32,
        _text: &'a str,
    ) -> BrowserFuture<'a, ()> {
        unreachable!()
    }
    fn press_key<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _key: &'a str,
    ) -> BrowserFuture<'a, ()> {
        unreachable!()
    }
    fn scroll<'a>(
        &'a self,
        _tab_id: &'a str,
        _page_token: &'a str,
        _delta_x: f64,
        _delta_y: f64,
    ) -> BrowserFuture<'a, ()> {
        unreachable!()
    }
    fn close(&self, tab_id: &str) -> AppResult<()> {
        self.closed
            .lock()
            .unwrap()
            .push((tab_id.to_string(), self.ui.emitted().len()));
        match &self.close_error {
            Some(message) => Err(AppError::from(message.as_str())),
            None => Ok(()),
        }
    }
}

/// 字段全部可预测的打开事件（tabId 固定，带 pane / reuse=false / caller）。
fn open_event(request_id: &str) -> BrowserOpenTabEvent {
    let mut event =
        BrowserOpenTabEvent::try_new_with(URL, Some("Dev"), Some("pane-1"), false).expect("event");
    event.tab_id = "tab-pre".to_string();
    event.request_id = Some(request_id.to_string());
    event.caller_session_id = Some("pty-caller".to_string());
    event
}

#[test]
fn open_reply_timeout_is_pinned() {
    assert_eq!(BROWSER_OPEN_REPLY_TIMEOUT, Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn open_browser_tab_goes_to_main_window_with_byte_identical_payload() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"tabId":"tab-actual","requestId":"req-1"}"#);
    let started = tokio::time::Instant::now();
    let reply = request_open_browser_tab(&ui, "req-1".to_string(), &open_event("req-1")).await;

    assert_eq!(
        reply.as_deref(),
        Ok(r#"{"tabId":"tab-actual","requestId":"req-1"}"#)
    );
    assert_eq!(started.elapsed(), Duration::ZERO);
    let emitted = ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, "orchestrator-open-browser-tab");
    assert_eq!(emitted[0].target.as_deref(), Some("main"));
    assert_eq!(emitted[0].pending_at_emit, vec!["req-1".to_string()]);
    // 手写期望文本（前端 useOrchestratorListener 的契约），不从同一结构体再序列化。
    assert_eq!(
        emitted[0].payload_json,
        r#"{"requestId":"req-1","tabId":"tab-pre","url":"http://localhost:3000/","title":"Dev","paneId":"pane-1","reuse":false,"callerSessionId":"pty-caller"}"#
    );
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test(start_paused = true)]
async fn open_browser_tab_optional_fields_are_omitted() {
    let ui = RecordingUi::new();
    ui.reply_with(r#"{"tabId":"t"}"#);
    let mut event = BrowserOpenTabEvent::try_new_with(URL, None, None, true).expect("event");
    event.tab_id = "tab-pre".to_string();
    event.request_id = Some("req-2".to_string());
    request_open_browser_tab(&ui, "req-2".to_string(), &event)
        .await
        .expect("reply");
    assert_eq!(
        ui.emitted()[0].payload_json,
        r#"{"requestId":"req-2","tabId":"tab-pre","url":"http://localhost:3000/","title":"localhost","reuse":true}"#
    );
}

#[tokio::test(start_paused = true)]
async fn open_browser_tab_emit_failure_aborts_immediately() {
    let ui = RecordingUi::new();
    ui.fail_emits("window gone");
    let started = tokio::time::Instant::now();
    let reply = request_open_browser_tab(&ui, "req-1".to_string(), &open_event("req-1")).await;

    assert_eq!(
        reply,
        Err("错误: 无法打开浏览器标签: window gone".to_string())
    );
    assert_eq!(started.elapsed(), Duration::ZERO, "Abort 不等超时");
    assert!(ui.pending_ids().is_empty());
}

#[tokio::test(start_paused = true)]
async fn open_browser_tab_times_out_after_two_seconds_and_drops_late_reply() {
    let ui = RecordingUi::new();
    let started = tokio::time::Instant::now();
    let reply = request_open_browser_tab(&ui, "req-1".to_string(), &open_event("req-1")).await;

    assert_eq!(
        reply,
        Err("错误: 打开浏览器标签超时，前端未确认实际 tabId".to_string())
    );
    assert_eq!(started.elapsed(), Duration::from_secs(2));
    assert!(ui.pending_ids().is_empty());
    assert!(
        !ui.reply("req-1", r#"{"tabId":"late"}"#),
        "迟到应答必须被丢弃"
    );
}

#[tokio::test(start_paused = true)]
async fn open_browser_tab_reports_closed_channel() {
    let ui = RecordingUi::new();
    ui.drop_pending_on_emit();
    let reply = request_open_browser_tab(&ui, "req-1".to_string(), &open_event("req-1")).await;
    assert_eq!(reply, Err("错误: 浏览器标签应答通道已关闭".to_string()));
}

/// 两个并发打开按 request id 各拿各的应答（逆序应答）。
#[tokio::test(start_paused = true)]
async fn concurrent_opens_are_correlated_by_request_id() {
    let ui = RecordingUi::new();
    let (event_a, event_b) = (open_event("req-a"), open_event("req-b"));
    let first = request_open_browser_tab(&ui, "req-a".to_string(), &event_a);
    let second = request_open_browser_tab(&ui, "req-b".to_string(), &event_b);
    let replier = async {
        while ui.pending_ids().len() < 2 {
            tokio::task::yield_now().await;
        }
        assert!(ui.reply("req-b", r#"{"tabId":"tab-b"}"#));
        assert!(ui.reply("req-a", r#"{"tabId":"tab-a"}"#));
    };
    let (first, second, ()) = tokio::join!(first, second, replier);
    assert_eq!(first.as_deref(), Ok(r#"{"tabId":"tab-a"}"#));
    assert_eq!(second.as_deref(), Ok(r#"{"tabId":"tab-b"}"#));
}

/// 往返 + 收尾：应答里的实际 tabId 一路到工具结果。
#[tokio::test(start_paused = true)]
async fn open_round_trip_then_finish_reports_reply_tab_id() {
    let ui = Arc::new(RecordingUi::new());
    ui.reply_with(r#"{"tabId":"tab-actual"}"#);
    let browser: Arc<dyn BrowserControl> = Arc::new(CloseBrowser::new(&ui, None));
    let event = open_event("req-1");
    let reply = request_open_browser_tab(ui.as_ref(), "req-1".to_string(), &event)
        .await
        .expect("reply");
    let output = finish_open_browser_tab(&browser, &event, &reply).await;
    let value: serde_json::Value = serde_json::from_str(&output).expect(&output);
    assert_eq!(
        value,
        serde_json::json!({"success": true, "tabId": "tab-actual", "url": URL, "title": "Dev"})
    );
}

#[test]
fn close_emits_to_main_only_after_native_close_succeeds() {
    let ui = Arc::new(RecordingUi::new());
    let browser = CloseBrowser::new(&ui, None);
    let output = close_browser_tab_and_sync(&browser, ui.as_ref(), "tab-1");

    assert_eq!(output, r#"{"success":true,"tabId":"tab-1"}"#);
    assert_eq!(
        browser.closed(),
        [("tab-1".to_string(), 0)],
        "关原生视图时还没发同步事件"
    );
    let emitted = ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, "orchestrator-close-browser-tab");
    assert_eq!(emitted[0].target.as_deref(), Some("main"));
    assert_eq!(emitted[0].payload_json, r#"{"tabId":"tab-1"}"#);
}

#[test]
fn close_failure_skips_frontend_sync() {
    let ui = Arc::new(RecordingUi::new());
    let browser = CloseBrowser::new(&ui, Some("unknown browser tab"));
    let output = close_browser_tab_and_sync(&browser, ui.as_ref(), "tab-1");

    assert!(output.starts_with("错误: "), "{output}");
    assert!(output.contains("unknown browser tab"), "{output}");
    assert!(ui.emitted().is_empty());
}

#[test]
fn close_sync_failure_is_reported_after_view_closed() {
    let ui = Arc::new(RecordingUi::new());
    ui.fail_emits("window gone");
    let browser = CloseBrowser::new(&ui, None);
    let output = close_browser_tab_and_sync(&browser, ui.as_ref(), "tab-1");

    assert_eq!(
        output,
        "错误: 浏览器视图已关闭，但标签同步失败: window gone"
    );
    assert_eq!(browser.closed().len(), 1);
}

// ============ 阶段 2.6：经 AppState::for_test 走真实 MCP 工具方法 ============

fn browser_test_app() -> TestApp {
    AppState::for_test(Arc::new(DirectiveTestBackend::default()))
}

/// `open_browser_tab` 工具：事件发给主窗口、带上本次 requestId；前端应答里的**实际** tabId
/// （复用已有标签时与预分配的不同）决定补建哪个 webview、工具结果回哪个 tabId。
#[tokio::test(start_paused = true)]
async fn open_browser_tab_tool_uses_actual_reply_tab_id_end_to_end() {
    let app = browser_test_app();
    app.ui.reply_with(r#"{"tabId":"tab-actual"}"#);
    let params: McpOpenBrowserTabParams =
        serde_json::from_value(serde_json::json!({ "url": URL })).expect("params");

    let output = DesktopTools::new(McpToolHandler::new(app.state.clone()))
        .open_browser_tab(Parameters(params), Extensions::default())
        .await;

    let emitted = app.ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, events::OPEN_BROWSER_TAB);
    assert_eq!(emitted[0].target.as_deref(), Some(events::MAIN_WINDOW));
    let payload = emitted[0].payload();
    let request_id = payload["requestId"]
        .as_str()
        .expect("requestId")
        .to_string();
    assert_eq!(emitted[0].pending_at_emit, vec![request_id]);
    let pre_allocated = payload["tabId"].as_str().expect("tabId").to_string();
    assert_ne!(pre_allocated, "tab-actual");
    assert_eq!(payload["url"], URL);

    // 前端没建 webview：宽限期满后按实际 tabId 补建，结果也回实际 tabId。
    assert_eq!(
        app.browser.ensured.lock().unwrap().clone(),
        vec![("tab-actual".to_string(), URL.to_string())]
    );
    let result: serde_json::Value = serde_json::from_str(&output).expect("json result");
    assert_eq!(result["success"], true);
    assert_eq!(result["tabId"], "tab-actual");
    assert_eq!(result["url"], URL);
    assert_eq!(result["background"], true);
    assert!(app.ui.pending_ids().is_empty());
}

/// 前端已按实际 tabId 建好 webview：不补建，结果不带 background。
#[tokio::test(start_paused = true)]
async fn open_browser_tab_tool_skips_backfill_when_frontend_view_exists() {
    let app = browser_test_app();
    app.browser
        .frontend_views
        .lock()
        .unwrap()
        .push("tab-actual".to_string());
    app.ui.reply_with(r#"{"tabId":"tab-actual"}"#);
    let params: McpOpenBrowserTabParams =
        serde_json::from_value(serde_json::json!({ "url": URL })).expect("params");

    let output = DesktopTools::new(McpToolHandler::new(app.state.clone()))
        .open_browser_tab(Parameters(params), Extensions::default())
        .await;

    assert!(app.browser.ensured.lock().unwrap().is_empty());
    let result: serde_json::Value = serde_json::from_str(&output).expect("json result");
    assert_eq!(result["tabId"], "tab-actual");
    assert!(result.get("background").is_none());
}

/// `browser_close` 工具：关原生视图，成功后同步主窗口；关闭失败不发事件。
#[test]
fn browser_close_tool_closes_view_then_syncs_main_window_end_to_end() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let app = browser_test_app();
    let params: McpBrowserTabParams =
        serde_json::from_value(serde_json::json!({ "tabId": "tab-9" })).expect("params");
    let output = runtime.block_on(
        DesktopTools::new(McpToolHandler::new(app.state.clone())).browser_close(Parameters(params)),
    );

    assert_eq!(output, r#"{"success":true,"tabId":"tab-9"}"#);
    assert_eq!(app.browser.closed.lock().unwrap().clone(), vec!["tab-9"]);
    let emitted = app.ui.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].event, events::CLOSE_BROWSER_TAB);
    assert_eq!(emitted[0].target.as_deref(), Some(events::MAIN_WINDOW));
    assert_eq!(emitted[0].payload_json, r#"{"tabId":"tab-9"}"#);

    let failing = browser_test_app();
    *failing.browser.close_error.lock().unwrap() = Some("unknown browser tab".to_string());
    let params: McpBrowserTabParams =
        serde_json::from_value(serde_json::json!({ "tabId": "tab-9" })).expect("params");
    let output = runtime.block_on(
        DesktopTools::new(McpToolHandler::new(failing.state.clone()))
            .browser_close(Parameters(params)),
    );
    assert_eq!(output, "错误: unknown browser tab");
    assert!(failing.ui.emitted().is_empty());
}
