//! 协议 v1 的端到端测试：真实监听 + tokio-tungstenite 客户端，走 `/ws/control`。

use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, ControlUplink, OrchestratorSnapshot, ToolSurface,
    UiAccept, UiProviderHello, UiReply, UiResult, ORCHESTRATOR_SNAPSHOT_PATH,
};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

use axum::body::Body;
use axum::http::Request;

use super::tests::{test_config, MockTerminalBackend};
use super::*;
use crate::ui_provider::UiCallRequest;

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn serve(config: DaemonConfig) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, router(config)).await.ok();
    });
    addr
}

async fn connect(addr: SocketAddr, kind: &str, instance: &str) -> Client {
    let url = format!("ws://{addr}/ws/control?token=secret&kind={kind}&instanceId={instance}");
    tokio_tungstenite::connect_async(url)
        .await
        .expect("connect")
        .0
}

fn hello_frame(instance: &str) -> WsMessage {
    WsMessage::Text(
        ControlUplink::UiProviderHello(hello(instance))
            .to_json()
            .into(),
    )
}

fn hello(instance: &str) -> UiProviderHello {
    UiProviderHello {
        protocol: 1,
        instance_id: instance.to_string(),
        capabilities: vec![
            "ui_provider_v1".to_string(),
            "ui_call_handshake_v1".to_string(),
        ],
        orchestrator_protocol: 1,
        app_version: "test".to_string(),
        bridge_endpoint: None,
    }
}

/// 读下一条协议 v1 下行；其他 control 帧（终端事件）跳过。
async fn next_protocol(ws: &mut Client, within: Duration) -> Option<ControlDownlink> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next())
            .await
            .ok()??
            .ok()?;
        if let WsMessage::Text(text) = frame {
            if let Ok(Some(message)) = ControlDownlink::parse(&text) {
                return Some(message);
            }
        }
    }
}

async fn wait_until(mut condition: impl FnMut() -> bool) {
    for _ in 0..200 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition not reached within 2s");
}

fn ui_request(deadline: Duration) -> UiCallRequest {
    UiCallRequest {
        cancel: None,
        tool: "list_panes".to_string(),
        surface: ToolSurface::Core,
        args: serde_json::json!({}),
        caller_launch_id: None,
        caller_bot_id: None,
        deadline,
    }
}

async fn fetch_snapshot(config: &DaemonConfig) -> OrchestratorSnapshot {
    let response = router(config.clone())
        .oneshot(
            Request::builder()
                .uri(ORCHESTRATOR_SNAPSHOT_PATH)
                .header(header::AUTHORIZATION, "Bearer secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("snapshot json")
}

fn config() -> DaemonConfig {
    test_config(
        "secret",
        "127.0.0.1:18099",
        Arc::new(MockTerminalBackend::default()),
    )
}

async fn accept_and_wait_for_go(ws: &mut Client, call_id: &str) {
    // 执行握手：先接单，拿到 uiGo 才执行。
    ws.send(WsMessage::Text(
        ControlUplink::UiAccept(UiAccept {
            call_id: call_id.to_string(),
        })
        .to_json()
        .into(),
    ))
    .await
    .unwrap();
    let Some(ControlDownlink::UiGo(go)) = next_protocol(ws, Duration::from_secs(5)).await else {
        panic!("uiGo expected");
    };
    assert_eq!(go.call_id, call_id);
    assert_eq!(go.deadline_ms, 5_000);
}

#[tokio::test]
async fn forwarded_call_carries_both_identities_and_returns_the_raw_tool_error() {
    let config = config();
    let addr = serve(config.clone()).await;
    let mut ws = connect(addr, "desktop", "forwarder").await;
    let mut message = hello("forwarder");
    message
        .capabilities
        .push(capabilities::UI_TOOL_FORWARD_V1.to_string());
    ws.send(WsMessage::Text(
        ControlUplink::UiProviderHello(message).to_json().into(),
    ))
    .await
    .unwrap();
    let Some(ControlDownlink::UiProviderWelcome(welcome)) =
        next_protocol(&mut ws, Duration::from_secs(5)).await
    else {
        panic!("welcome expected");
    };
    assert!(welcome.accepted && welcome.primary);
    assert!(welcome
        .capabilities
        .iter()
        .any(|c| c == capabilities::UI_TOOL_FORWARD_V1));

    let orchestrator = config.orchestrator().clone();
    let mut request = ui_request(Duration::from_secs(5));
    request.caller_bot_id = Some("bot-1".into());
    request.caller_launch_id = Some("launch-1".into());
    let call = tokio::spawn(async move { orchestrator.providers().forward(request).await });
    let Some(ControlDownlink::UiCall(wire)) = next_protocol(&mut ws, Duration::from_secs(5)).await
    else {
        panic!("uiCall expected");
    };
    assert_eq!(wire.caller_launch_id.as_deref(), Some("launch-1"));
    assert_eq!(wire.caller_bot_id.as_deref(), Some("bot-1"));
    accept_and_wait_for_go(&mut ws, &wire.call_id).await;
    let text = " 原始正文\n☃ ";
    ws.send(WsMessage::Text(
        ControlUplink::UiResult(UiResult::tool_error(&wire.call_id, text))
            .to_json()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(call.await.unwrap(), Ok(UiReply::ToolError(text.into())));
}

#[tokio::test]
async fn desktop_hello_is_welcomed_and_serves_a_ui_call_over_the_socket() {
    let config = config();
    let addr = serve(config.clone()).await;
    let mut ws = connect(addr, "desktop", "app-a").await;
    ws.send(hello_frame("app-a")).await.unwrap();

    let Some(ControlDownlink::UiProviderWelcome(welcome)) =
        next_protocol(&mut ws, Duration::from_secs(5)).await
    else {
        panic!("welcome expected");
    };
    assert!(welcome.accepted && welcome.primary);

    let orchestrator = config.orchestrator().clone();
    let call = tokio::spawn(async move {
        orchestrator
            .providers()
            .call(ui_request(Duration::from_secs(5)))
            .await
    });
    let Some(ControlDownlink::UiCall(ui_call)) =
        next_protocol(&mut ws, Duration::from_secs(5)).await
    else {
        panic!("uiCall expected");
    };
    accept_and_wait_for_go(&mut ws, &ui_call.call_id).await;
    ws.send(WsMessage::Text(
        ControlUplink::UiResult(UiResult::ok(&ui_call.call_id, "[]"))
            .to_json()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(call.await.unwrap(), Ok("[]".to_string()));

    // 既有消息仍走旧解析器，连接不受影响。
    ws.send(WsMessage::Text(
        r#"{"type":"hiddenSessions","sessions":[]}"#.into(),
    ))
    .await
    .unwrap();
    assert_eq!(config.desktop_client_count(), 1);
}

#[tokio::test]
async fn desktop_without_hello_is_counted_but_not_a_ui_provider() {
    // 旧桌面：连上 control，从不发 hello。
    let config = config();
    let addr = serve(config.clone()).await;
    let mut ws = connect(addr, "desktop", "legacy").await;
    wait_until(|| config.desktop_client_count() == 1).await;
    let error = config
        .orchestrator()
        .providers()
        .call(ui_request(Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_NOT_RUNNING);
    assert!(next_protocol(&mut ws, Duration::from_millis(100))
        .await
        .is_none());
}

#[tokio::test]
async fn hello_on_a_web_connection_gets_no_welcome() {
    let config = config();
    let addr = serve(config.clone()).await;
    let mut ws = connect(addr, "web", "web-1").await;
    ws.send(hello_frame("web-1")).await.unwrap();
    assert!(next_protocol(&mut ws, Duration::from_millis(200))
        .await
        .is_none());
    assert_eq!(config.orchestrator().providers().provider_count(), 0);
}

#[tokio::test]
async fn snapshot_route_requires_the_daemon_token() {
    let response = router(config())
        .oneshot(
            Request::builder()
                .uri(ORCHESTRATOR_SNAPSHOT_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn reconnect_fails_in_flight_calls_and_snapshot_survives_until_acked() {
    let config = config();
    config.orchestrator().outbox().push(
        "sess-1",
        serde_json::json!({ "sessionId": "sess-1", "taskId": "t1" }),
    );
    let addr = serve(config.clone()).await;

    let mut first = connect(addr, "desktop", "app-a").await;
    first.send(hello_frame("app-a")).await.unwrap();
    assert!(matches!(
        next_protocol(&mut first, Duration::from_secs(5)).await,
        Some(ControlDownlink::UiProviderWelcome(_))
    ));
    assert_eq!(fetch_snapshot(&config).await.pending_launches.len(), 1);

    // 调用在途时断线：以 DESKTOP_DISCONNECTED 结束，结果未知、不重试。
    let orchestrator = config.orchestrator().clone();
    let call = tokio::spawn(async move {
        orchestrator
            .providers()
            .call(ui_request(Duration::from_secs(30)))
            .await
    });
    assert!(matches!(
        next_protocol(&mut first, Duration::from_secs(5)).await,
        Some(ControlDownlink::UiCall(_))
    ));
    first.close(None).await.unwrap();
    drop(first);
    let error = tokio::time::timeout(Duration::from_secs(5), call)
        .await
        .expect("call settles after disconnect")
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_DISCONNECTED);
    wait_until(|| config.orchestrator().providers().provider_count() == 0).await;

    // 重连 + 重新 hello：再次成为 primary，快照里断线期间的启动还在。
    let mut second = connect(addr, "desktop", "app-a").await;
    second.send(hello_frame("app-a")).await.unwrap();
    let Some(ControlDownlink::UiProviderWelcome(welcome)) =
        next_protocol(&mut second, Duration::from_secs(5)).await
    else {
        panic!("welcome expected after reconnect");
    };
    assert!(welcome.primary);
    let snapshot = fetch_snapshot(&config).await;
    assert_eq!(snapshot.pending_launches.len(), 1);
    assert_eq!(snapshot.pending_launches[0].payload["taskId"], "t1");

    // primary 回执之后出队。
    second
        .send(WsMessage::Text(
            r#"{"type":"launchAck","sessionId":"sess-1","tabId":"tab-1"}"#.into(),
        ))
        .await
        .unwrap();
    wait_until(|| config.orchestrator().outbox().list().is_empty()).await;
    assert!(fetch_snapshot(&config).await.pending_launches.is_empty());
}
