//! 网关转发的集成测试：本地起一个假上游，验证脱敏、鉴权头透传、状态码与响应头、SSE 逐块透传。

use super::*;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use std::io::Write;
use tokio::sync::{mpsc, oneshot};

const KEY: &str = "sk-ant-api03-AbCdEf0123456789abcdefGHIJ";

#[derive(Clone)]
struct Upstream {
    seen: mpsc::UnboundedSender<(String, HeaderMap, Bytes)>,
    release: Arc<Mutex<Option<oneshot::Receiver<()>>>>,
}

async fn echo(AxumState(state): AxumState<Upstream>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let path = match parts.uri.query() {
        Some(query) => format!("{}?{query}", parts.uri.path()),
        None => parts.uri.path().to_string(),
    };
    state.seen.send((path, parts.headers, bytes)).unwrap();
    Response::builder()
        .status(StatusCode::CREATED)
        .header("x-upstream", "yes")
        .header("content-type", "application/json")
        .body(Body::from("{\"ok\":true}"))
        .unwrap()
}

/// 先发一块，等测试方收到后放行，再发第二块：网关若缓冲整段响应就会卡住。
async fn sse(AxumState(state): AxumState<Upstream>) -> Response {
    use futures_util::StreamExt;
    let release = state.release.lock().take().expect("single SSE call");
    let first = futures_util::stream::once(async {
        Ok::<_, std::io::Error>(Bytes::from("event: a\ndata: 1\n\n"))
    });
    let second = futures_util::stream::once(async move {
        release.await.ok();
        Ok::<_, std::io::Error>(Bytes::from("event: b\ndata: 2\n\n"))
    });
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(first.chain(second)))
        .unwrap()
}

/// 上游回 302：网关必须原样交回，不能自己跟过去（会把 x-api-key 带走、把 POST 变 GET）。
async fn moved() -> Response {
    Response::builder()
        .status(StatusCode::FOUND)
        .header("location", "/api/v1/elsewhere")
        .body(Body::empty())
        .unwrap()
}

async fn start_upstream() -> (
    String,
    mpsc::UnboundedReceiver<(String, HeaderMap, Bytes)>,
    oneshot::Sender<()>,
) {
    let (seen, received) = mpsc::unbounded_channel();
    let (release_tx, release_rx) = oneshot::channel();
    let state = Upstream {
        seen,
        release: Arc::new(Mutex::new(Some(release_rx))),
    };
    let app = Router::new()
        .route("/api/v1/messages", post(echo))
        .route("/api/v1/stream", post(sse))
        .route("/api/v1/moved", post(moved))
        .route("/api/v1/elsewhere", axum::routing::any(echo))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/api"), received, release_tx)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn forwards_redacted_body_with_auth_headers_status_and_query_intact() {
    let (upstream, mut received, _release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    gateway.bind_session(&route.token, "s1");

    let body = serde_json::json!({
        "model": "m",
        "messages": [{"role": "user", "content": [
            {"type": "thinking", "thinking": KEY, "signature": "sig"},
            {"type": "text", "text": format!("my key is {KEY}")}
        ]}]
    });
    let response = client()
        .post(format!("{}/v1/messages?beta=true", route.base_url))
        .header("x-api-key", "real-key-123")
        .header("authorization", "Bearer real-token-xyz")
        .header("anthropic-version", "2023-06-01")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["x-upstream"], "yes");
    assert_eq!(response.text().await.unwrap(), "{\"ok\":true}");

    let (path, headers, bytes) = received.recv().await.unwrap();
    assert_eq!(path, "/api/v1/messages?beta=true");
    assert_eq!(headers["x-api-key"], "real-key-123");
    assert_eq!(headers["authorization"], "Bearer real-token-xyz");
    assert_eq!(headers["anthropic-version"], "2023-06-01");
    let forwarded: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(forwarded["messages"][0]["content"][0]["thinking"], KEY);
    let text = forwarded["messages"][0]["content"][1]["text"]
        .as_str()
        .unwrap();
    assert!(
        text.starts_with("my key is [REDACTED:anthropic_key:"),
        "{text}"
    );

    let stats = gateway.session_stats("s1").unwrap();
    assert_eq!(stats.distinct, 1);
    assert_eq!(stats.by_kind.get("anthropic_key"), Some(&1));
    assert_eq!(stats.requests, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn gzip_request_bodies_are_decoded_and_redacted() {
    let (upstream, mut received, _release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    let raw =
        serde_json::to_vec(&serde_json::json!({"messages": [{"role": "user", "content": KEY}]}))
            .unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&raw).unwrap();
    let response = client()
        .post(format!("{}/v1/messages", route.base_url))
        .header("content-encoding", "gzip")
        .header("content-type", "application/json")
        .body(encoder.finish().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let (_, headers, bytes) = received.recv().await.unwrap();
    assert!(headers.get("content-encoding").is_none());
    let forwarded: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(forwarded["messages"][0]["content"]
        .as_str()
        .unwrap()
        .starts_with("[REDACTED:"));

    let refused = client()
        .post(format!("{}/v1/messages", route.base_url))
        .header("content-encoding", "zstd")
        .body("opaque")
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test(flavor = "multi_thread")]
async fn sse_is_streamed_chunk_by_chunk() {
    let (upstream, _received, release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    let mut response = client()
        .post(format!("{}/v1/stream", route.base_url))
        .json(&serde_json::json!({"messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let first = tokio::time::timeout(std::time::Duration::from_secs(5), response.chunk())
        .await
        .expect("first SSE chunk must arrive before the upstream finishes")
        .unwrap()
        .unwrap();
    assert_eq!(first, Bytes::from("event: a\ndata: 1\n\n"));
    release.send(()).unwrap();
    let mut rest = Vec::new();
    while let Some(chunk) = response.chunk().await.unwrap() {
        rest.extend_from_slice(&chunk);
    }
    assert_eq!(rest, b"event: b\ndata: 2\n\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_or_released_routes_are_rejected() {
    let (upstream, _received, _release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    gateway.bind_session(&route.token, "s2");
    gateway.release_session("s2");
    assert!(gateway.session_stats("s2").is_none());
    let response = client()
        .post(format!("{}/v1/messages", route.base_url))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[test]
fn bad_upstreams_fail_with_the_launch_error_code() {
    let gateway = RedactGateway::new();
    let error = gateway.register_route("ftp://x", None, None).unwrap_err();
    assert_eq!(error.code(), Some(REDACT_GATEWAY_UNAVAILABLE));
    assert!(
        !gateway.is_running(),
        "bad upstream must not start the listener"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn redirects_are_returned_to_the_cli_not_followed() {
    let (upstream, mut received, _release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    let response = client()
        .post(format!("{}/v1/moved", route.base_url))
        .header("x-api-key", "real-key-123")
        .json(&serde_json::json!({"messages": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()["location"], "/api/v1/elsewhere");
    assert!(
        received.try_recv().is_err(),
        "gateway must not follow the redirect"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn unparseable_model_bodies_are_refused_not_forwarded() {
    let (upstream, mut received, _release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    let body =
        format!(r#"{{"temperature":1e400,"messages":[{{"role":"user","content":"{KEY}"}}]}}"#);
    let response = client()
        .post(format!("{}/v1/messages", route.base_url))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        received.try_recv().is_err(),
        "nothing may reach the upstream"
    );

    // 截断的 emoji（孤立代理）照常解析并脱敏转发。
    let body = format!(r#"{{"messages":[{{"role":"user","content":"\ud83d {KEY}"}}]}}"#);
    let response = client()
        .post(format!("{}/v1/messages", route.base_url))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let (_, _, bytes) = received.recv().await.unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(KEY));
}

#[tokio::test(flavor = "multi_thread")]
async fn zstd_request_bodies_are_decoded_and_redacted() {
    let (upstream, mut received, _release) = start_upstream().await;
    let gateway = RedactGateway::new();
    let route = gateway.register_route(&upstream, None, None).unwrap();
    let raw = format!(r#"{{"input":"{KEY}"}}"#);
    let frame = super::server::tests::zstd_raw_frame(raw.as_bytes());
    let response = client()
        .post(format!("{}/v1/messages", route.base_url))
        .header("content-encoding", "zstd")
        .header("content-type", "application/json")
        .body(frame)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let (_, headers, bytes) = received.recv().await.unwrap();
    assert!(headers.get("content-encoding").is_none());
    assert!(!String::from_utf8_lossy(&bytes).contains(KEY));
}

#[tokio::test(flavor = "multi_thread")]
async fn persisted_key_keeps_placeholders_stable_across_processes() {
    let dir = tempfile::tempdir().unwrap();
    let key_path = dir.path().join("redact-gateway.key");
    let (upstream, mut received, _release) = start_upstream().await;
    let mut seen = Vec::new();
    for _ in 0..2 {
        // 两个网关实例 = 两次进程生命周期。
        let gateway = RedactGateway::new();
        gateway.use_key_file(&key_path);
        let route = gateway.register_route(&upstream, None, None).unwrap();
        client()
            .post(format!("{}/v1/messages", route.base_url))
            .json(&serde_json::json!({"messages": [{"role": "user", "content": KEY}]}))
            .send()
            .await
            .unwrap();
        let (_, _, bytes) = received.recv().await.unwrap();
        seen.push(bytes);
    }
    assert_eq!(seen[0], seen[1]);
}

/// socks5 代理必须真走 SOCKS 握手（首字节 0x05），不能被当成 HTTP CONNECT（首字节 `C`）——
/// 缺 reqwest 的 socks feature 时就是后者，每个请求都 502。
#[tokio::test(flavor = "multi_thread")]
async fn socks5_proxy_speaks_socks_not_http_connect() {
    use tokio::io::AsyncReadExt;
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("socks5h://{}", proxy.local_addr().unwrap());
    let (first_byte_tx, first_byte_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = proxy.accept().await.unwrap();
        let mut byte = [0_u8; 1];
        stream.read_exact(&mut byte).await.unwrap();
        let _ = first_byte_tx.send(byte[0]);
    });
    let gateway = RedactGateway::new();
    let route = gateway
        .register_route("http://upstream.test/api", Some(&proxy_url), None)
        .unwrap();
    let request = client()
        .post(format!("{}/v1/messages", route.base_url))
        .json(&serde_json::json!({"messages": []}))
        .timeout(std::time::Duration::from_secs(10))
        .send();
    let (first, _) = tokio::join!(first_byte_rx, request);
    assert_eq!(first.unwrap(), 0x05, "socks5 handshake expected");
}

#[test]
fn shared_routes_are_reused_per_upstream_and_proxy() {
    let gateway = RedactGateway::new();
    let a = gateway
        .register_shared_route("https://api.openai.com/v1", None, None)
        .unwrap();
    let b = gateway
        .register_shared_route("https://api.openai.com/v1/", None, None)
        .unwrap();
    assert_eq!(a.token, b.token);
    assert_eq!(a.base_url, b.base_url);
    let proxied = gateway
        .register_shared_route(
            "https://api.openai.com/v1",
            Some("http://127.0.0.1:9"),
            None,
        )
        .unwrap();
    assert_ne!(a.token, proxied.token);
    let other = gateway
        .register_shared_route("https://relay.test/v1", None, None)
        .unwrap();
    assert_ne!(a.token, other.token);
    // 被撤掉的共享路由会重新登记，而不是交回一条失效的。
    gateway.release_route(&a.token);
    let again = gateway
        .register_shared_route("https://api.openai.com/v1", None, None)
        .unwrap();
    assert_ne!(again.token, a.token);
}
