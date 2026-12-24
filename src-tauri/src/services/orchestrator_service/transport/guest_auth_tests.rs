//! 访客令牌与来源地址策略的请求级测试：经生产 `build_router`（`rest_router`）发真实请求，
//! 来源地址按 `into_make_service_with_connect_info` 的方式以 `ConnectInfo` 扩展给出。
use super::test_support::*;
use super::*;
use axum::body::Body;
use axum::extract::ConnectInfo;
use cc_panes_orchestrator::guest_tokens::GuestGrantRequest;
use cc_panes_orchestrator::remote_access::RemotePeerPolicy;
use tower::ServiceExt;

const LOOPBACK_PEER: &str = "127.0.0.1:50123";
const LAN_PEER: &str = "192.168.1.20:50123";

fn app() -> TestApp {
    let app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    set_guest_access(&app.state, true);
    app
}

fn set_guest_access(state: &AppState, enabled: bool) {
    let mut settings = state.settings_service.get_settings();
    settings.orchestrator.allow_remote_callers = enabled;
    state.settings_service.update_settings(settings).unwrap();
}

fn issue(state: &AppState, launch_id: &str) -> String {
    state
        .guest_tokens
        .issue(GuestGrantRequest {
            device_id: "dev-win".into(),
            launch_id: launch_id.into(),
            label: "Win PC".into(),
        })
        .unwrap()
}

/// 带来源地址的请求；`bearer: None` = 不带 Authorization 头。
async fn call(
    router: &Router,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    peer: Option<&str>,
    body: Option<serde_json::Value>,
) -> StatusCode {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let mut request = builder
        .body(Body::from(
            body.map(|value| value.to_string()).unwrap_or_default(),
        ))
        .unwrap();
    if let Some(peer) = peer {
        let addr: std::net::SocketAddr = peer.parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(addr));
    }
    router.clone().oneshot(request).await.unwrap().status()
}

async fn mcp_init(
    router: &Router,
    path: &str,
    bearer: Option<&str>,
    peer: Option<&str>,
) -> StatusCode {
    call(
        router,
        "POST",
        path,
        bearer,
        peer,
        Some(mcp_initialize_body()),
    )
    .await
}

#[tokio::test]
async fn guest_token_is_accepted_on_core_mcp_via_bearer_or_query() {
    let app = app();
    let token = issue(&app.state, "remote-launch");
    let router = rest_router(app.state.clone());

    assert_eq!(
        mcp_init(&router, "/mcp", Some(&token), None).await,
        StatusCode::OK
    );
    let query = format!("/mcp?token={token}&launchId=spoofed");
    assert_eq!(
        mcp_init(&router, &query, None, Some(LAN_PEER)).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn guest_token_is_rejected_everywhere_but_core_mcp() {
    let app = app();
    let token = issue(&app.state, "remote-launch");
    let router = rest_router(app.state.clone());

    for surface in ["/mcp-full", "/mcp-hub"] {
        assert_eq!(
            mcp_init(&router, surface, Some(&token), None).await,
            StatusCode::FORBIDDEN,
            "{surface}"
        );
        let query = format!("{surface}?token={token}");
        assert_eq!(
            mcp_init(&router, &query, None, None).await,
            StatusCode::FORBIDDEN,
            "{surface}"
        );
    }
    for (method, path) in [
        ("GET", "/api/sessions"),
        ("GET", "/api/projects"),
        ("GET", "/mesh/ping"),
        ("GET", "/acp/ping"),
        ("GET", "/automations/ping"),
    ] {
        assert_eq!(
            call(&router, method, path, Some(&token), None, None).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
}

#[tokio::test]
async fn revoked_guest_token_is_an_ordinary_invalid_token() {
    let app = app();
    let token = issue(&app.state, "remote-launch");
    let router = rest_router(app.state.clone());
    app.state
        .guest_tokens
        .revoke_launch("remote-launch")
        .unwrap();
    assert_eq!(
        mcp_init(&router, "/mcp", Some(&token), None).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn default_policy_keeps_remote_master_requests_working() {
    // bindMode=all / auto+WSL：端口原本就对外，主令牌请求保持旧行为。
    let app = app();
    assert_eq!(app.state.remote_peers, RemotePeerPolicy::default());
    let router = rest_router(app.state.clone());
    assert_eq!(
        mcp_init(&router, "/mcp", Some(TEST_TOKEN), Some(LAN_PEER)).await,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &router,
            "GET",
            "/api/sessions",
            Some(TEST_TOKEN),
            Some(LAN_PEER),
            None
        )
        .await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn guest_only_policy_rejects_remote_master_but_keeps_loopback_and_guests() {
    let app = app();
    let token = issue(&app.state, "remote-launch");
    let mut state = app.state.clone();
    state.remote_peers = RemotePeerPolicy {
        guest_only_remote: true,
    };
    let router = rest_router(state);

    // 非回环来源：主令牌、无令牌一律 403，MCP 与 REST、公开的 health 都一样。
    assert_eq!(
        mcp_init(&router, "/mcp", Some(TEST_TOKEN), Some(LAN_PEER)).await,
        StatusCode::FORBIDDEN
    );
    let query = format!("/mcp-full?token={TEST_TOKEN}");
    assert_eq!(
        mcp_init(&router, &query, None, Some(LAN_PEER)).await,
        StatusCode::FORBIDDEN
    );
    for path in ["/api/sessions", "/api/health", "/mesh/ping"] {
        assert_eq!(
            call(&router, "GET", path, Some(TEST_TOKEN), Some(LAN_PEER), None).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    // 拿不到来源地址：按非回环处理。
    assert_eq!(
        mcp_init(&router, "/mcp", Some(TEST_TOKEN), None).await,
        StatusCode::FORBIDDEN
    );

    // 回环来源：主令牌照旧。
    assert_eq!(
        mcp_init(&router, "/mcp", Some(TEST_TOKEN), Some(LOOPBACK_PEER)).await,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &router,
            "GET",
            "/api/sessions",
            Some(TEST_TOKEN),
            Some(LOOPBACK_PEER),
            None
        )
        .await,
        StatusCode::OK
    );

    // 远程访客：只有 /mcp。
    assert_eq!(
        mcp_init(&router, "/mcp", Some(&token), Some(LAN_PEER)).await,
        StatusCode::OK
    );
    assert_eq!(
        mcp_init(&router, "/mcp-full", Some(&token), Some(LAN_PEER)).await,
        StatusCode::FORBIDDEN
    );
}

/// 真实监听：`into_make_service_with_connect_info` 确实给中间件填了来源地址——否则
/// `guest_only_remote` 下回环的主令牌请求也会被 fail-closed 拒掉。
#[tokio::test]
async fn real_listener_supplies_the_peer_address() {
    let app = app();
    let mut state = app.state.clone();
    state.remote_peers = RemotePeerPolicy {
        guest_only_remote: true,
    };
    let router = rest_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .ok();
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let response = client
        .get(format!("http://{addr}/api/sessions"))
        .bearer_auth(TEST_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    server.abort();
}

#[tokio::test]
async fn disabling_remote_callers_blocks_existing_grants_on_every_interface() {
    let app = app();
    let token = issue(&app.state, "previous-launch");
    set_guest_access(&app.state, false);
    let router = rest_router(app.state.clone());
    for peer in [LAN_PEER, LOOPBACK_PEER] {
        assert_eq!(
            mcp_init(&router, "/mcp", Some(&token), Some(peer)).await,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        mcp_init(&router, "/mcp", Some(TEST_TOKEN), Some(LAN_PEER)).await,
        StatusCode::OK
    );
}
