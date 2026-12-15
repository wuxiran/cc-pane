//! S8b-3b：真实 HTTP 和任期工具面。桌面一端通过生产 control 消息和定向队列模拟，
//! 只有执行工具体的部分换成指定结果，不启动原生窗口、不调用外部工具。

use super::{host, request, stop, Env, Mcp, DESKTOP_OWNED_TOOLS, WAIT};
use crate::orchestrator_control::{ControlConnection, OrchestratorControl, UplinkOutcome};
use crate::ui_provider::{DirectedQueue, DirectedReceiver};
use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, ControlUplink, HostRole, ToolSurface, UiAccept, UiCall,
    UiError, UiProviderHello, UiResult, CONTROL_PROTOCOL_VERSION, ORCHESTRATOR_PROTOCOL_VERSION,
};
use cc_panes_orchestrator::service::host_surface::{desktop_not_running_text, forward_deadline};
use futures_util::FutureExt;
use serde_json::{json, Value};

pub(super) struct Desktop<'a> {
    control: &'a OrchestratorControl,
    conn: ControlConnection,
    rx: DirectedReceiver,
}

impl<'a> Desktop<'a> {
    async fn connect(control: &'a OrchestratorControl, forwards: bool) -> Self {
        Self::connect_with_bridge(control, forwards, None).await
    }

    pub(super) async fn connect_with_bridge(
        control: &'a OrchestratorControl,
        forwards: bool,
        bridge_endpoint: Option<cc_panes_api::control::BridgeEndpoint>,
    ) -> Self {
        let conn_id = control.providers().next_connection_id();
        let (queue, rx) = DirectedQueue::channel(conn_id, 8);
        let conn = ControlConnection {
            conn_id,
            is_desktop: true,
            queue,
        };
        control.connection_opened(&conn);
        let mut desktop = Self { control, conn, rx };
        let mut caps = vec![
            capabilities::HOST_COORDINATION_V1.to_owned(),
            capabilities::HOST_EVENTS_V1.to_owned(),
            capabilities::UI_PROVIDER_V1.to_owned(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_owned(),
        ];
        if forwards {
            caps.push(capabilities::UI_TOOL_FORWARD_V1.to_owned());
        }
        desktop.send(ControlUplink::UiProviderHello(UiProviderHello {
            protocol: CONTROL_PROTOCOL_VERSION,
            instance_id: format!("app-{conn_id}"),
            capabilities: caps,
            orchestrator_protocol: ORCHESTRATOR_PROTOCOL_VERSION,
            app_version: "test".into(),
            bridge_endpoint,
        }));
        let ControlDownlink::UiProviderWelcome(welcome) = desktop.next().await else {
            panic!("expected welcome");
        };
        assert!(welcome.accepted && welcome.primary);
        assert_eq!(welcome.host, HostRole::Daemon);
        assert!(welcome
            .capabilities
            .iter()
            .any(|cap| cap == capabilities::UI_CALL_HANDSHAKE_V1));
        assert_eq!(
            welcome
                .capabilities
                .iter()
                .any(|cap| cap == capabilities::UI_TOOL_FORWARD_V1),
            forwards
        );
        desktop
    }

    fn send(&self, frame: ControlUplink) {
        assert_eq!(
            self.control.handle_text(&self.conn, &frame.to_json()),
            UplinkOutcome::Handled
        );
    }

    async fn next(&mut self) -> ControlDownlink {
        let text = tokio::time::timeout(WAIT, self.rx.next(self.control.providers()))
            .await
            .expect("control deadline")
            .expect("connection open");
        ControlDownlink::parse(&text)
            .expect("control JSON")
            .expect("downlink")
    }

    fn assert_idle(&mut self) {
        assert!(self
            .rx
            .next(self.control.providers())
            .now_or_never()
            .is_none());
        assert_eq!(self.control.providers().pending_count(), 0);
    }

    async fn answer(&mut self, result: impl FnOnce(String) -> UiResult) -> UiCall {
        let ControlDownlink::UiCall(call) = self.next().await else {
            panic!("expected uiCall");
        };
        self.send(ControlUplink::UiAccept(UiAccept {
            call_id: call.call_id.clone(),
        }));
        let ControlDownlink::UiGo(go) = self.next().await else {
            panic!("expected uiGo");
        };
        assert_eq!(go.call_id, call.call_id);
        let budget = forward_deadline(&call.tool, &call.args).expect("desktop tool");
        assert_eq!(
            u128::from(go.deadline_ms),
            budget.as_millis(),
            "{}",
            call.tool
        );
        assert!((1..=go.deadline_ms).contains(&call.deadline_ms));
        self.send(ControlUplink::UiResult(result(go.call_id)));
        call
    }
}

impl Drop for Desktop<'_> {
    fn drop(&mut self) {
        self.control.connection_closed(&self.conn);
    }
}

#[tokio::test]
async fn all_desktop_tools_cross_the_handshake_and_keep_the_raw_reply() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let mut desktop = Desktop::connect(&running.control, true).await;
    let full = Mcp::open(
        port,
        "/mcp-full?launchId=L-9&acpChatId=bot-peer%2D7",
        &token,
    )
    .await;
    // 工具参数由桌面解析。这里刻意放入与 URL 不同的身份字段，确认它们只作为参数传递。
    let args = json!({"callerBotId":"other","callerLaunchId":"other","extra":[null,{"n":19}]});
    for tool in DESKTOP_OWNED_TOOLS {
        let raw = format!("  {tool}\n执行结果  ");
        let (reply, call) = tokio::join!(
            full.call(tool, args.clone()),
            desktop.answer(|id| UiResult::ok(id, &raw))
        );
        assert_eq!(call.tool, tool);
        assert_eq!(call.surface, ToolSurface::Full);
        assert_eq!(call.args, args);
        assert_eq!(call.caller_launch_id.as_deref(), Some("L-9"));
        assert_eq!(call.caller_bot_id.as_deref(), Some("peer-7"));
        assert_eq!(reply, (false, raw));
    }
    let core = Mcp::open(port, "/mcp", &token).await;
    // Full 才有的工具在 daemon 就应被拦下，绝不发给桌面。
    let (failed, text) = core.call("get_bot", json!({"bot":"peer"})).await;
    assert!(failed);
    let rejected: Value = serde_json::from_str(&text).expect("structured refusal");
    assert_eq!(rejected["code"], codes::UI_TOOL_NOT_FORWARDABLE);
    assert_eq!(rejected["mayHaveExecuted"], false);
    desktop.assert_idle();

    // Core 面 + 非默认的参数期限 + 原始 isError（不能再包一层 UI_TOOL_FAILED）。
    let args = json!({"bot":"peer","text":"hello","timeoutSecs":17});
    let raw = r#"{"message":"桌面返回的原始错误"}"#;
    let (reply, call) = tokio::join!(
        core.call("message_contact", args.clone()),
        desktop.answer(|id| UiResult::tool_error(id, raw))
    );
    assert_eq!(call.tool, "message_contact");
    assert_eq!(call.surface, ToolSurface::Core);
    assert_eq!(call.args, args);
    assert_eq!((call.caller_launch_id, call.caller_bot_id), (None, None));
    assert_eq!(reply, (true, raw.to_owned()));
    desktop.assert_idle();
    drop(desktop);
    stop(running).await;
}

#[tokio::test]
async fn invalid_params_is_a_protocol_error_but_transport_failure_is_a_tool_error() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let mut desktop = Desktop::connect(&running.control, true).await;
    let mcp = Mcp::open(port, "/mcp", &token).await;
    let rpc = json!({
        "jsonrpc":"2.0", "id":4, "method":"tools/call",
        "params":{"name":"ccchan_say", "arguments":{}}
    });
    let message = "failed to deserialize parameters: missing field `text`";
    let (reply, call) = tokio::join!(
        mcp.post(&rpc),
        desktop
            .answer(|id| UiResult::err(id, UiError::new(codes::UI_TOOL_INVALID_PARAMS, message)))
    );
    assert_eq!(call.tool, "ccchan_say");
    assert_eq!(reply.status, 200);
    let response = reply.rpc(4);
    assert_eq!(response["error"]["code"], -32602);
    assert_eq!(response["error"]["message"], message);
    assert!(response.get("result").is_none());

    let error = UiError::new(codes::UI_CALL_EXECUTION_TIMEOUT, "no reply after uiGo");
    let (reply, _) = tokio::join!(
        mcp.call("list_panes", json!({})),
        desktop.answer(|id| UiResult::err(id, error.clone()))
    );
    assert_eq!(reply, (true, error.tool_error_text("list_panes")));
    desktop.assert_idle();
    drop(desktop);
    stop(running).await;
}

#[tokio::test]
async fn a_legacy_primary_never_receives_the_call_or_falls_back_to_a_secondary() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let mcp = Mcp::open(port, "/mcp", &token).await;
    let mut capable = Desktop::connect(&running.control, true).await;
    let mut legacy = Desktop::connect(&running.control, false).await;
    let (failed, text) = mcp.call("list_panes", json!({})).await;
    assert!(failed);
    let error: Value = serde_json::from_str(&text).expect("structured failure");
    assert_eq!(error["code"], codes::DESKTOP_NOT_READY);
    assert_eq!(error["retryable"], true);
    assert_eq!(error["mayHaveExecuted"], false);
    legacy.assert_idle();
    capable.assert_idle();
    drop(legacy);
    // 仍用原 MCP 会话，primary 变更后下一个请求应直接恢复。
    let (reply, call) = tokio::join!(
        mcp.call("list_panes", json!({})),
        capable.answer(|id| UiResult::ok(id, "restored"))
    );
    assert_eq!(call.tool, "list_panes");
    assert_eq!(reply, (false, "restored".into()));
    drop(capable);
    assert_eq!(
        mcp.call("list_panes", json!({})).await,
        (true, desktop_not_running_text("list_panes"))
    );
    stop(running).await;
}

#[tokio::test]
async fn rest_ccchan_say_checks_auth_and_forwards_normalized_args_to_the_primary() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let path = "/api/ccchan/say";
    let bearer = format!("Bearer {token}");
    let auth = [("Authorization", bearer.as_str())];
    let body = json!({"text":"  hello  ","durationMs":1});
    let unavailable = request(port, "POST", path, &auth, Some(&body)).await;
    assert_eq!(unavailable.status, 503, "{}", unavailable.body);
    let expected_error: Value =
        serde_json::from_str(&desktop_not_running_text("ccchan_say")).unwrap();
    assert_eq!(unavailable.json(), expected_error);

    let mut desktop = Desktop::connect(&running.control, true).await;
    assert_eq!(
        request(port, "POST", path, &[], Some(&body)).await.status,
        401
    );
    let empty = json!({"text":"   "});
    assert_eq!(
        request(port, "POST", path, &auth, Some(&empty))
            .await
            .status,
        400
    );
    desktop.assert_idle();
    let expected = json!({"success":true,"text":"hello","durationMs":1200});
    let (response, call) = tokio::join!(
        request(port, "POST", path, &auth, Some(&body)),
        desktop.answer(|id| UiResult::ok(id, expected.to_string()))
    );
    assert_eq!(call.tool, "ccchan_say");
    assert_eq!(call.surface, ToolSurface::Full);
    assert_eq!(call.args, json!({"text":"hello","durationMs":1200}));
    assert_eq!((call.caller_launch_id, call.caller_bot_id), (None, None));
    assert_eq!(response.status, 200, "{}", response.body);
    assert_eq!(response.json(), expected);

    // ccchan_say 的本地实现将投递失败编码为普通文本；REST 不能误判成 200。
    let (failure, _) = tokio::join!(
        request(port, "POST", path, &auth, Some(&body)),
        desktop.answer(|id| UiResult::ok(id, "错误: Failed to deliver ccchan message: offline"))
    );
    assert_eq!(failure.status, 400);
    assert_eq!(
        failure.json(),
        json!({"error":"Failed to deliver ccchan message: offline"})
    );
    desktop.assert_idle();
    drop(desktop);
    stop(running).await;
}

/// 用户在桌面接单之前取消 MCP 请求。保留原 POST 连接，避免把断线导致的
/// future drop 当成 notifications/cancelled 已经生效。
#[tokio::test]
async fn mcp_cancellation_withdraws_the_call_before_a_late_accept() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let mut desktop = Desktop::connect(&running.control, true).await;
    let mcp = Mcp::open(port, "/mcp", &token).await;
    let request_id = 41;
    let rpc = json!({
        "jsonrpc":"2.0", "id":request_id, "method":"tools/call",
        "params":{"name":"ccchan_say", "arguments":{"text":"cancel before accept"}}
    });
    let cancel = json!({
        "jsonrpc":"2.0", "method":"notifications/cancelled",
        "params":{"requestId":request_id,"reason":"user cancelled"}
    });
    let (response, ()) = tokio::join!(mcp.post(&rpc), async {
        let ControlDownlink::UiCall(call) = desktop.next().await else {
            panic!("expected uiCall");
        };
        assert_eq!(call.tool, "ccchan_say");
        let ack = mcp.post(&cancel).await;
        assert_eq!(ack.status, 202, "{}", ack.body);
        let ControlDownlink::UiCancel(withdrawn) = desktop.next().await else {
            panic!("expected uiCancel before uiGo");
        };
        assert_eq!(withdrawn.call_id, call.call_id);
        assert_eq!(
            withdrawn.reason,
            cc_panes_api::control::UiCancelReason::ClientCancelled
        );
        desktop.send(ControlUplink::UiAccept(UiAccept {
            call_id: call.call_id,
        }));
        desktop.assert_idle();
    });
    // rmcp 收到取消后会摘掉该请求的 SSE 路由，原 POST 不保证再有 JSON-RPC 响应体。
    assert_eq!(response.status, 200);
    drop(desktop);
    stop(running).await;
}

#[tokio::test]
async fn hook_observations_reach_desktops_but_notifications_only_reach_primary() {
    use cc_panes_orchestrator::notification::{HOOK_OBSERVED, HOST_NOTICE};
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let mut a = Desktop::connect(&running.control, true).await;
    let mut b = Desktop::connect(&running.control, true).await;
    let auth = format!("Bearer {token}");
    let event =
        json!({"ccPaneEvent":"prompt-before","ptySessionId":"s1","payload":{"prompt":"test"}});
    assert_eq!(
        request(
            port,
            "POST",
            "/api/hook-event",
            &[("Authorization", &auth)],
            Some(&event)
        )
        .await
        .status,
        200
    );
    for desktop in [&mut a, &mut b] {
        let ControlDownlink::OrchestratorEvent(observed) = desktop.next().await else {
            panic!("expected observation")
        };
        assert_eq!(observed.event, HOOK_OBSERVED);
        assert_eq!(observed.payload["sessionId"], "s1");
    }
    let notification = json!({"kind":"info","title":"update"});
    let response = request(
        port,
        "POST",
        "/api/notifications/trigger",
        &[("Authorization", &auth)],
        Some(&notification),
    )
    .await;
    assert_eq!(response.status, 200, "{}", response.body);
    let ControlDownlink::OrchestratorEvent(observed) = b.next().await else {
        panic!("expected notification")
    };
    assert_eq!(observed.event, HOST_NOTICE);
    assert_eq!(observed.payload["title"], "update");
    a.assert_idle();
    drop((a, b));
    stop(running).await;
}
