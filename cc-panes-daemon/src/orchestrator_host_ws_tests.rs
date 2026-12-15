//! route B S8a：真实 `/ws/control` 连接驱动宿主选举的输入（连接分类、hello、断开），
//! 以及 daemon 私有 API 上的宿主状态与交接路由。不起 supervisor、不绑编排端口。

use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::Request;
use cc_panes_api::control::{ControlUplink, UiProviderHello};
use futures_util::SinkExt;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

use super::tests::{test_config, MockTerminalBackend};
use super::*;
use serde_json::Value;

const LONG: Duration = Duration::from_secs(3600);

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

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(addr: SocketAddr, kind: &str, instance: &str) -> Client {
    let url = format!("ws://{addr}/ws/control?token=secret&kind={kind}&instanceId={instance}");
    tokio_tungstenite::connect_async(url)
        .await
        .expect("connect")
        .0
}

/// 等 host link 满足条件：每次变化（watch）重判，总时长有上限。
async fn until_link(config: &DaemonConfig, what: &str, mut pred: impl FnMut() -> bool) {
    let mut changes = config.orchestrator().host_link().subscribe();
    let reached = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if pred() {
                return;
            }
            if changes.changed().await.is_err() {
                return;
            }
        }
    })
    .await;
    assert!(reached.is_ok() && pred(), "timed out waiting for {what}");
}

fn view(
    config: &DaemonConfig,
    hello_timeout: Duration,
) -> crate::orchestrator_host::election::DesktopView {
    config
        .orchestrator()
        .host_link()
        .desktops(Instant::now(), hello_timeout)
        .0
}

#[tokio::test]
async fn control_connections_feed_the_host_election() {
    let config = test_config(
        "secret",
        "127.0.0.1:18099",
        Arc::new(MockTerminalBackend::default()),
    );
    let addr = serve(config.clone()).await;

    // 非桌面连接不参与选举。
    let cli = connect(addr, "cli", "cli-1").await;
    // 桌面连上、未 hello：超时内「未定类」，超时后算旧桌面。
    let mut desktop = connect(addr, "desktop", "app-a").await;
    until_link(&config, "desktop registered", || {
        view(&config, LONG).awaiting_hello == 1
    })
    .await;
    assert_eq!(view(&config, Duration::ZERO).legacy, 1);
    assert_eq!(view(&config, LONG).newest_protocol, None);

    // hello 之后：带协议号的新桌面。
    desktop
        .send(WsMessage::Text(
            ControlUplink::UiProviderHello(UiProviderHello {
                protocol: 1,
                instance_id: "app-a".to_string(),
                capabilities: vec![
                    "ui_provider_v1".to_string(),
                    cc_panes_api::control::capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
                    cc_panes_api::control::capabilities::HOST_COORDINATION_V1.to_string(),
                ],
                orchestrator_protocol: 1,
                app_version: "test".to_string(),
                bridge_endpoint: None,
            })
            .to_json()
            .into(),
        ))
        .await
        .expect("hello");
    until_link(&config, "hello recorded", || {
        view(&config, Duration::ZERO).newest_protocol == Some(1)
    })
    .await;
    assert_eq!(view(&config, Duration::ZERO).legacy, 0);

    // 断开：不再计入。
    drop(desktop);
    until_link(&config, "desktop gone", || {
        let current = view(&config, Duration::ZERO);
        current.legacy == 0 && current.awaiting_hello == 0 && current.newest_protocol.is_none()
    })
    .await;
    drop(cli);
}

async fn call(config: &DaemonConfig, method: &str, path: &str, auth: bool) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if auth {
        request = request.header(header::AUTHORIZATION, "Bearer secret");
    }
    let response = router(config.clone())
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn status_reports_the_host_capability_and_handover_is_authenticated() {
    let config = test_config(
        "secret",
        "127.0.0.1:18099",
        Arc::new(MockTerminalBackend::default()),
    );
    let (status, body) = call(&config, "GET", "/api/daemon/status", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["capabilities"],
        serde_json::json!(["orchestrator_host_v1", "idle_shutdown_v1"])
    );
    // supervisor 没起（默认 desktop 下的样子）：disabled。
    assert_eq!(body["orchestrator"]["enabled"], false);
    assert_eq!(body["orchestrator"]["phase"], "disabled");
    // 桌面侧按「缺失即降级」反序列化同一份载荷。
    let parsed: cc_panes_core::services::TerminalDaemonStatus =
        serde_json::from_value(body).expect("desktop parses the status");
    assert!(parsed.orchestrator.is_some());

    let (status, _) = call(&config, "POST", "/api/orchestrator/handover", false).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(!config
        .orchestrator()
        .host_link()
        .handover_pending(Instant::now(), LONG));
    let (status, body) = call(&config, "POST", "/api/orchestrator/handover", true).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["accepted"], true);
    assert!(config
        .orchestrator()
        .host_link()
        .handover_pending(Instant::now(), LONG));
}

#[tokio::test]
async fn rotation_is_private_and_needs_an_active_term() {
    let cfg = test_config(
        "secret",
        "127.0.0.1:18099",
        Arc::new(MockTerminalBackend::default()),
    );
    for (auth, expected) in [
        ("Bearer session", StatusCode::UNAUTHORIZED),
        ("Bearer secret", StatusCode::CONFLICT),
    ] {
        let req = Request::builder()
            .method("POST")
            .uri("/api/orchestrator/rotate-token")
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"epoch":1}"#))
            .unwrap();
        assert_eq!(
            router(cfg.clone()).oneshot(req).await.unwrap().status(),
            expected
        );
    }
}
