//! S8b-3a（docs/123 §8.4.4 D1）：桌面执行 daemon 转发来的「桌面执行」工具。
//!
//! 「同一个结果」的比对对象是**真实的本地调用**：经生产 `build_router` 发 MCP `tools/call`
//! （不绑端口，`tower::oneshot`），与同一个 `AppState` 上的转发执行逐字比较。
use super::super::host_surface_desktop_tests::{mcp_call, mcp_session, result_text};
use super::super::test_support::*;
use super::*;
use crate::services::ui_provider_link::{UiProviderSession, OUTBOUND_CAPACITY};
use cc_panes_api::control::{
    capabilities, ControlDownlink, ControlUplink, HostRole, UiAccept, UiCancel, UiCancelReason,
    UiGo, UiProviderWelcome, UiResult,
};
use cc_panes_orchestrator::service::host_surface::{
    CRATE_BODIED_DESKTOP_TOOLS, DESKTOP_HOSTED_TOOLS, DESKTOP_OWNED_TOOLS,
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn app() -> TestApp {
    AppState::for_test(Arc::new(DirectiveTestBackend::default()))
}

/// 构造计数的分发：`state` 每被构造一次计一次。
fn dispatcher_over(state: AppState) -> (ForwardedToolDispatcher, Arc<AtomicUsize>) {
    let builds = Arc::new(AtomicUsize::new(0));
    let counter = builds.clone();
    let dispatcher = ForwardedToolDispatcher::lazy(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        state.clone()
    });
    (dispatcher, builds)
}

fn ui_call(tool: &str, surface: ToolSurface, args: serde_json::Value) -> UiCall {
    UiCall {
        call_id: format!("ui-{tool}"),
        tool: tool.to_string(),
        surface,
        args,
        caller_launch_id: Some("L-9".to_string()),
        caller_bot_id: Some("b1".to_string()),
        deadline_ms: 5_000,
    }
}

/// 本地经 MCP 调用：`(正文, isError)`。
async fn local(router: &Router, tool: &str, args: serde_json::Value) -> (String, bool) {
    let path = "/mcp-full?launchId=L-9&acpChatId=bot-b1";
    let session = mcp_session(router, path).await;
    let response = mcp_call(router, path, &session, tool, args).await;
    (
        result_text(&response),
        response["result"]["isError"] == true,
    )
}

/// 转发执行：`(正文, isError)`。
async fn forwarded(
    dispatcher: &ForwardedToolDispatcher,
    tool: &str,
    args: serde_json::Value,
) -> (String, bool) {
    match dispatcher
        .dispatch(ui_call(tool, ToolSurface::Full, args))
        .await
    {
        UiDispatchOutcome::Text(text) => (text, false),
        UiDispatchOutcome::ToolError(text) => (text, true),
        other => panic!("{tool}: forwarded call did not run: {other:?}"),
    }
}

/// 每组一个代表：Bot、Mesh、内置浏览器（17 个桌面函数体）；编辑器 / 布局（前端往返）、
/// AI 面板（带调用方 `launchId`）、cc酱、共享 MCP、通知（22 个 crate 函数体）。
/// 转发执行的正文与 `isError` 与本地 MCP 调用逐字相同，副作用也相同。
#[tokio::test]
async fn forwarded_calls_match_local_calls_in_every_group() {
    let app = app();
    app.ui
        .reply_with(r#"{"layouts":[{"layoutId":"l1","panes":[]}]}"#);
    let router = rest_router(app.state.clone());
    let (dispatcher, builds) = dispatcher_over(app.state.clone());

    let samples = [
        ("get_bot", json!({"bot": "b"})),
        ("list_contacts", json!({})),
        ("browser_list_tabs", json!({})),
        ("list_panes", json!({})),
        ("list_open_files", json!({})),
        (
            "open_ai_panel",
            json!({"title": "t", "format": "markdown", "content": "c"}),
        ),
        ("ccchan_say", json!({"text": "hi", "durationMs": 1500})),
        ("get_shared_mcp_status", json!({})),
        (
            "trigger_notification",
            json!({"kind": "info", "title": "t", "body": "b"}),
        ),
    ];
    for (tool, args) in samples {
        let expected = local(&router, tool, args.clone()).await;
        let actual = forwarded(&dispatcher, tool, args).await;
        assert_eq!(actual, expected, "{tool}");
        assert!(!actual.0.is_empty(), "{tool}");
    }
    // 调用方的 launchId 原样到了 crate 函数体（解析不到会话时的拒绝正文里带着它）。
    let (panel, _) = forwarded(
        &dispatcher,
        "open_ai_panel",
        json!({"title": "t", "format": "markdown", "content": "c"}),
    )
    .await;
    assert!(panel.contains("L-9"), "{panel}");
    // 副作用也一样：本地一次、转发一次。
    assert_eq!(
        app.ui.ccchan_says.lock().unwrap().clone(),
        vec![("hi".to_string(), 1500), ("hi".to_string(), 1500)]
    );
    // 「UI 提供者 AppState」只构造一次。
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

/// 参数解析失败：本地是 rmcp 的 JSON-RPC `invalid_params`；转发回 `UI_TOOL_INVALID_PARAMS`，
/// 正文逐字相同（转发方据此还原成同一个协议错误），并且确定没执行。
#[tokio::test]
async fn forwarded_bad_params_match_the_local_invalid_params_error() {
    let app = app();
    let router = rest_router(app.state.clone());
    let (dispatcher, _) = dispatcher_over(app.state.clone());
    for (tool, args) in [
        // 桌面函数体（17 个之一）
        (
            "create_bot",
            json!({"name": "n", "engineId": "claude", "remotePolicy": "full"}),
        ),
        // crate 函数体（22 个之一）
        ("ccchan_say", json!({})),
    ] {
        let path = "/mcp-full";
        let session = mcp_session(&router, path).await;
        let response = mcp_call(&router, path, &session, tool, args.clone()).await;
        assert_eq!(response["error"]["code"], -32602, "{tool}: {response}");
        let local_message = response["error"]["message"].as_str().unwrap().to_string();

        let UiDispatchOutcome::Failed(error) = dispatcher
            .dispatch(ui_call(tool, ToolSurface::Full, args))
            .await
        else {
            panic!("{tool}: bad params must not run");
        };
        assert_eq!(error.code, codes::UI_TOOL_INVALID_PARAMS, "{tool}");
        assert_eq!(error.message, local_message, "{tool}");
        assert!(error.never_executed());
    }
    assert!(app.ui.ccchan_says.lock().unwrap().is_empty());
}

/// D 以外的工具（会写编排表的、只读的、不存在的）一律拒绝：确定没执行，连 `AppState`
/// 都不构造。
#[tokio::test]
async fn forwarded_call_outside_the_set_is_refused() {
    let app = app();
    let (dispatcher, builds) = dispatcher_over(app.state.clone());
    for tool in [
        "dispatch_task",
        "create_task_binding",
        "message_tab",
        "memory_stats",
        "no_such_tool",
        "",
    ] {
        let outcome = dispatcher
            .dispatch(ui_call(tool, ToolSurface::Full, json!({})))
            .await;
        let UiDispatchOutcome::Failed(error) = outcome else {
            panic!("{tool:?} must be refused, got {outcome:?}");
        };
        assert_eq!(error.code, codes::UI_TOOL_NOT_FORWARDABLE, "{tool:?}");
        assert!(error.message.starts_with("NOT_FORWARDABLE"), "{tool:?}");
        assert!(error.never_executed() && !error.retryable);
    }
    assert_eq!(builds.load(Ordering::SeqCst), 0);
    assert!(!dispatcher.state_built());
    assert!(app.ui.emitted().is_empty());
}

/// 工具面检查：core 面上不存在的 D 工具被拒绝（同一个工具在 full 面上照常执行）；
/// 工具面不认识的一律拒绝。
#[tokio::test]
async fn forwarded_call_outside_its_surface_is_refused() {
    let app = app();
    let (dispatcher, builds) = dispatcher_over(app.state.clone());
    let off_core: Vec<&str> = DESKTOP_OWNED_TOOLS
        .iter()
        .copied()
        .filter(|tool| !cc_cli_adapters::CORE_MCP_TOOLS.contains(tool))
        .collect();
    assert!(
        off_core.contains(&"get_shared_mcp_status"),
        "fixture: get_shared_mcp_status is full-only ({off_core:?})"
    );
    for tool in &off_core {
        let UiDispatchOutcome::Failed(error) = dispatcher
            .dispatch(ui_call(tool, ToolSurface::Core, json!({})))
            .await
        else {
            panic!("{tool} must be refused on the core surface");
        };
        assert_eq!(error.code, codes::UI_TOOL_NOT_FORWARDABLE, "{tool}");
        assert!(error.message.starts_with("NOT_ON_SURFACE"), "{tool}");
    }
    for surface in [ToolSurface::Unknown] {
        let UiDispatchOutcome::Failed(error) = dispatcher
            .dispatch(ui_call("browser_list_tabs", surface, json!({})))
            .await
        else {
            panic!("unknown surface must be refused");
        };
        assert_eq!(error.code, codes::UI_TOOL_NOT_FORWARDABLE);
    }
    assert_eq!(builds.load(Ordering::SeqCst), 0);
    // 同一个工具在 full 面上照常执行；core 面上有的 D 工具在 core 面上也照常执行。
    assert!(matches!(
        dispatcher
            .dispatch(ui_call(
                "get_shared_mcp_status",
                ToolSurface::Full,
                json!({})
            ))
            .await,
        UiDispatchOutcome::Text(_)
    ));
    assert!(matches!(
        dispatcher
            .dispatch(ui_call("browser_list_tabs", ToolSurface::Core, json!({})))
            .await,
        UiDispatchOutcome::Text(_)
    ));
}

/// 调用方身份原样进 `UiToolCall`；工具面、参数也原样。
#[test]
fn caller_identity_flows_through_unchanged() {
    let call = forwarded_tool_call(ui_call(
        "update_bot",
        ToolSurface::Full,
        json!({"bot": "x"}),
    ))
    .expect("update_bot is forwardable");
    assert_eq!(
        call,
        UiToolCall {
            tool: "update_bot".to_string(),
            surface: McpSurface::Full,
            args: json!({"bot": "x"}),
            caller_launch_id: Some("L-9".to_string()),
            caller_bot_id: Some("b1".to_string()),
        }
    );
    let mut anonymous = ui_call("get_bot", ToolSurface::Full, json!({}));
    anonymous.caller_launch_id = None;
    anonymous.caller_bot_id = None;
    let call = forwarded_tool_call(anonymous).unwrap();
    assert_eq!((call.caller_launch_id, call.caller_bot_id), (None, None));
}

/// 两个子集不相交、并集恰好是 D：每个 D 工具都有且只有一个函数体入口。
#[test]
fn every_desktop_owned_tool_has_exactly_one_body_entry() {
    let mut union: Vec<&str> = DESKTOP_HOSTED_TOOLS
        .iter()
        .chain(CRATE_BODIED_DESKTOP_TOOLS.iter())
        .copied()
        .collect();
    union.sort_unstable();
    let before = union.len();
    union.dedup();
    assert_eq!(union.len(), before, "a tool has two body entries");
    let mut owned = DESKTOP_OWNED_TOOLS.to_vec();
    owned.sort_unstable();
    assert_eq!(union, owned);
}

// ============ 与 S7 握手合起来：真实分发下的超时 / 取消保证 ============

fn forward_welcome() -> ControlDownlink {
    ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: true,
        primary: true,
        host: HostRole::Daemon,
        lease_epoch: None,
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
            capabilities::UI_TOOL_FORWARD_V1.to_string(),
        ],
        reason: None,
    })
}

fn say(call_id: &str, deadline_ms: u64) -> ControlDownlink {
    ControlDownlink::UiCall(UiCall {
        call_id: call_id.to_string(),
        deadline_ms,
        ..ui_call(
            "ccchan_say",
            ToolSurface::Core,
            json!({"text": call_id, "durationMs": 100}),
        )
    })
}

fn go(call_id: &str) -> ControlDownlink {
    ControlDownlink::UiGo(UiGo {
        call_id: call_id.to_string(),
        deadline_ms: 5_000,
    })
}

fn cancel(call_id: &str, reason: UiCancelReason) -> ControlDownlink {
    ControlDownlink::UiCancel(UiCancel {
        call_id: call_id.to_string(),
        reason,
    })
}

async fn next_uplink(rx: &mut tokio::sync::mpsc::Receiver<String>) -> ControlUplink {
    let text = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("uplink within 5s")
        .expect("outbound open");
    ControlUplink::parse(&text)
        .unwrap()
        .expect("protocol frame")
}

async fn expect_accept(rx: &mut tokio::sync::mpsc::Receiver<String>, call_id: &str) {
    assert_eq!(
        next_uplink(rx).await,
        ControlUplink::UiAccept(UiAccept {
            call_id: call_id.to_string(),
        })
    );
}

fn said(app: &TestApp) -> Vec<String> {
    app.ui
        .ccchan_says
        .lock()
        .unwrap()
        .iter()
        .map(|(text, _)| text.clone())
        .collect()
}

/// S7 的保证在真实分发下照旧：
/// - daemon 判超时（`uiCancel{timeout}`）或撤销（`uiCancel{clientCancelled}`）的调用，之后即使
///   再来 `uiGo` 也永不执行；
/// - 接单窗口过了还没 `uiGo` 的调用被放弃，迟到的 `uiGo` 不执行；
/// - 放行的调用恰好执行一次，结果与本地调用相同。
#[tokio::test(start_paused = true)]
async fn timed_out_or_cancelled_calls_never_execute_with_the_real_dispatcher() {
    let app = app();
    let (dispatcher, _) = dispatcher_over(app.state.clone());
    let (tx, mut rx) = tokio::sync::mpsc::channel(OUTBOUND_CAPACITY);
    let mut session = UiProviderSession::new(Arc::new(dispatcher), tx);
    session.handle(forward_welcome());

    for (id, reason) in [
        ("timed-out", UiCancelReason::Timeout),
        ("cancelled", UiCancelReason::ClientCancelled),
    ] {
        session.handle(say(id, 1_000));
        expect_accept(&mut rx, id).await;
        session.handle(cancel(id, reason));
        session.handle(go(id));
    }
    // 取消先于调用到达：迟到的调用不再执行。
    session.handle(cancel("early", UiCancelReason::Timeout));
    session.handle(say("early", 1_000));
    session.handle(go("early"));
    // 接单窗口（1 s + 宽限）过了还没放行：放弃，迟到的 uiGo 不执行。
    session.handle(say("abandoned", 1_000));
    expect_accept(&mut rx, "abandoned").await;
    tokio::time::sleep(
        Duration::from_millis(1_000)
            + crate::services::ui_provider_link::GO_WAIT_SLACK
            + Duration::from_millis(10),
    )
    .await;
    session.handle(go("abandoned"));
    tokio::task::yield_now().await;
    assert!(said(&app).is_empty(), "nothing ran: {:?}", said(&app));
    assert_eq!(session.in_flight_count(), 0);

    // 放行的调用恰好执行一次；重复的 uiGo 不再执行。
    session.handle(say("released", 1_000));
    expect_accept(&mut rx, "released").await;
    session.handle(go("released"));
    session.handle(go("released"));
    let ControlUplink::UiResult(result) = next_uplink(&mut rx).await else {
        panic!("released call answers uiResult");
    };
    let router = rest_router(app.state.clone());
    let path = "/mcp";
    let mcp = mcp_session(&router, path).await;
    let local = mcp_call(
        &router,
        path,
        &mcp,
        "ccchan_say",
        json!({"text": "released", "durationMs": 100}),
    )
    .await;
    assert_eq!(result, UiResult::ok("released", result_text(&local)));
    assert_eq!(said(&app), vec!["released", "released"]);
}

/// 放行之后的取消是尽力而为：中止在跑的调用、不回结果；已经发生的副作用收不回。
#[tokio::test(start_paused = true)]
async fn cancel_after_go_aborts_the_running_call_without_a_result() {
    let app = app();
    // 前端永不应答：list_panes 会一直等它的查询。
    let (dispatcher, _) = dispatcher_over(app.state.clone());
    let (tx, mut rx) = tokio::sync::mpsc::channel(OUTBOUND_CAPACITY);
    let mut session = UiProviderSession::new(Arc::new(dispatcher), tx);
    session.handle(forward_welcome());
    session.handle(ControlDownlink::UiCall(ui_call(
        "list_panes",
        ToolSurface::Core,
        json!({}),
    )));
    expect_accept(&mut rx, "ui-list_panes").await;
    session.handle(go("ui-list_panes"));
    // 跑起来了：查询已经发给前端（副作用已发生）。
    for _ in 0..50 {
        if !app.ui.emitted().is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(app.ui.emitted().len(), 1, "the query reached the frontend");
    assert_eq!(session.in_flight_count(), 1);
    session.handle(cancel("ui-list_panes", UiCancelReason::ClientCancelled));
    assert_eq!(session.in_flight_count(), 0);
    tokio::time::sleep(Duration::from_secs(10)).await;
    let quiet = tokio::time::timeout(Duration::from_millis(80), rx.recv()).await;
    assert!(quiet.is_err(), "no result after cancel: {quiet:?}");
}

/// D1 的守卫（源码层面）：「UI 提供者 `AppState`」的构造路径只拼 `AppState`，不绑端口、
/// 不发 manifest、不装 listener / 驱动器 / 监督 / 扫描，也不 spawn；组合根只在
/// `orchestrator.host != desktop` 的分支里装真实分发。
#[test]
fn ui_provider_state_installs_no_orchestration_side_effects() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let lifecycle =
        std::fs::read_to_string(dir.join("src/services/orchestrator_service/lifecycle.rs"))
            .expect("read lifecycle.rs");
    for function in [
        "fn ui_provider_state",
        "fn assemble_state",
        "fn tauri_ui_ports",
    ] {
        let body = fn_body(&lifecycle, function);
        for needle in [
            "spawn",
            "install_transition_listeners",
            "subscribe",
            "bind_fixed_port",
            "orchestrator_manifest_lifecycle",
            "set_orchestrator_info",
            "spawn_workflow_driver",
            "worker_supervision",
            "level_scan",
            "start_desktop_lease",
            "build_router",
        ] {
            assert!(!body.contains(needle), "{function} contains `{needle}`");
        }
    }
    // start() 自己装 listener：守卫看的确实是不同的函数体。
    assert!(fn_body(&lifecycle, "pub fn start").contains("install_transition_listeners"));

    // 组合根里装分发的函数是 orchestrator.rs 的私有函数，别的文件调不到，只看这一个文件即可。
    let lib = std::fs::read_to_string(dir.join("src/startup/orchestrator.rs"))
        .expect("read startup/orchestrator.rs");
    assert_eq!(
        lib.matches("install_forwarded_tool_dispatcher(app.handle())")
            .count(),
        1
    );
    let gate = lib
        .find("if settings_svc.get_settings().orchestrator.desktop_is_host() {")
        .expect("host-mode gate in setup");
    let install = lib
        .find("install_forwarded_tool_dispatcher(app.handle())")
        .unwrap();
    let else_branch = lib[gate..].find("} else {").map(|at| gate + at).unwrap();
    assert!(
        else_branch < install && install < else_branch + 300,
        "the real dispatcher is installed only in the non-desktop branch"
    );
}

/// `needle` 开头的那个函数的花括号体（按括号配对；源码里这几个函数体不含字符串里的括号）。
fn fn_body<'a>(source: &'a str, needle: &str) -> &'a str {
    let start = source
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} not found"));
    let open = start + source[start..].find('{').unwrap();
    let mut depth = 0usize;
    for (offset, ch) in source[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open..=open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("{needle}: unbalanced braces")
}
