//! Real daemon listener, ephemeral desktop HTTP / WS server and production
//! hello registration. Never use the developer's data, config or fixed ports.
use super::forwarding_tests::Desktop;
use super::{host, request, stop, Env, WAIT};
use axum::{
    extract::{ws::WebSocketUpgrade, Request},
    http::{header, HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use cc_panes_api::control::{BridgeEndpoint, BRIDGE_ROLE_HEADER};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

const SECRET: &str = "0123456789abcdef0123456789abcdef";

fn check(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .is_some_and(|v| v == &format!("Bearer {SECRET}"))
}

async fn echo(request: Request) -> Response {
    if !check(request.headers()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 10 * 1024 * 1024).await.unwrap();
    let body = serde_json::from_slice::<Value>(&bytes).ok();
    let header = |name| parts.headers.get(name).and_then(|v| v.to_str().ok());
    (
        StatusCode::ACCEPTED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "role":header(BRIDGE_ROLE_HEADER), "origin":header("x-ccpanes-origin"),
            "cookie":header("cookie"), "method":parts.method.as_str(),
            "uri":parts.uri.to_string(), "body":body
        })),
    )
        .into_response()
}

async fn ws(headers: HeaderMap, uri: Uri, ws: WebSocketUpgrade) -> Response {
    if !check(&headers) || headers[BRIDGE_ROLE_HEADER] != "proxy" {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if uri.path().ends_with("/missing") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"code":"ACP_SESSION_NOT_FOUND"})),
        )
            .into_response();
    }
    ws.on_upgrade(move |mut socket| async move {
        let path = uri.to_string();
        if socket
            .send(axum::extract::ws::Message::Text(path.into()))
            .await
            .is_err()
        {
            return;
        }
        while let Some(Ok(message)) = socket.recv().await {
            if socket.send(message).await.is_err() {
                break;
            }
        }
    })
}

pub(super) async fn desktop_server() -> BridgeEndpoint {
    let router = Router::new().route("/acp/ws/{id}", get(ws)).fallback(echo);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    BridgeEndpoint {
        url,
        token: SECRET.into(),
    }
}

#[tokio::test]
async fn bridge_offline_and_legacy_primary_do_not_leak_requests_to_secondary() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let bearer = format!("Bearer {token}");
    let auth = [("Authorization", bearer.as_str())];
    for path in [
        "/acp/chats",
        "/mesh/bots",
        "/automations",
        "/provider-export/redeem",
    ] {
        assert_eq!(request(port, "GET", path, &[], None).await.status, 401);
        let reply = request(port, "GET", path, &auth, None).await;
        assert_eq!(reply.status, 503, "{path}");
        assert_eq!(reply.json()["code"], "HOST_UNAVAILABLE");
    }
    let desktop =
        Desktop::connect_with_bridge(&running.control, true, Some(desktop_server().await)).await;
    let legacy = Desktop::connect_with_bridge(&running.control, false, None).await;
    assert_eq!(
        request(port, "GET", "/acp/chats", &auth, None).await.status,
        503
    );
    drop(legacy);
    assert_eq!(
        request(port, "GET", "/acp/chats", &auth, None).await.status,
        202
    );
    let invalid = Desktop::connect_with_bridge(
        &running.control,
        true,
        Some(BridgeEndpoint {
            url: "http://localhost:0/path".into(),
            token: SECRET.into(),
        }),
    )
    .await;
    assert_eq!(
        request(port, "GET", "/acp/chats", &auth, None).await.status,
        503
    );
    drop(invalid);
    drop(desktop);
    assert_eq!(
        request(port, "GET", "/acp/chats", &auth, None).await.status,
        503
    );
    stop(running).await;
}

#[tokio::test]
async fn bridge_http_preserves_body_path_and_trust_at_all_mounts() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let web = format!(
        "Bearer {}",
        env.manifest().unwrap()["bridge"]["token"].as_str().unwrap()
    );
    let session = format!("Bearer {token}");
    let desktop =
        Desktop::connect_with_bridge(&running.control, true, Some(desktop_server().await)).await;
    for (method, path, bearer, role) in [
        (
            "POST",
            "/acp/chats/test/prompt?kind=new%2Ftype",
            &web,
            "proxy",
        ),
        ("PATCH", "/mesh/bots/bot-1", &session, "session"),
        ("PUT", "/automations/auto-1", &web, "proxy"),
        ("POST", "/provider-export/redeem", &session, "session"),
        ("POST", "/api/heavy-jobs/acquire", &session, "session"),
    ] {
        let args = json!({"key":"内容","nested":[12,null,true]});
        let reply = request(
            port,
            method,
            path,
            &[
                ("Authorization", bearer),
                ("x-ccpanes-origin", "device%3APhone"),
                (BRIDGE_ROLE_HEADER, "proxy"),
                ("Cookie", "not-for-the-private-hop"),
            ],
            Some(&args),
        )
        .await;
        assert_eq!(reply.status, 202, "{path}: {}", reply.body);
        assert_eq!(reply.header("cache-control"), Some("no-store"));
        assert_eq!(
            reply.json(),
            json!({"role":role, "origin":(role=="proxy").then_some("device%3APhone"),
            "cookie":null, "method":method, "uri":path,"body":args})
        );
    }
    assert_eq!(
        request(
            port,
            "GET",
            "/api/heavy-jobs/",
            &[("Authorization", &web)],
            None
        )
        .await
        .status,
        401
    );
    drop(desktop);
    stop(running).await;
}

#[tokio::test]
async fn bridge_disabled_heavy_job_contract_when_the_desktop_is_absent() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let bearer = format!("Bearer {token}");
    let auth = [("Authorization", bearer.as_str())];
    assert_eq!(
        request(port, "GET", "/api/heavy-jobs", &[], None)
            .await
            .status,
        401
    );
    let list = request(port, "GET", "/api/heavy-jobs", &auth, None).await;
    assert_eq!(list.status, 200);
    assert_eq!(list.json()["enabled"], false);
    // The desktop uses axum get(handle_list), which also supports HEAD.
    let head = request(port, "HEAD", "/api/heavy-jobs", &auth, None).await;
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    for (path, args, result) in [
        (
            "acquire",
            json!({"sessionId":"s", "cmd":"build"}),
            json!({"outcome":"passthrough","reason":"gate disabled"}),
        ),
        (
            "release",
            json!({"leaseId":"expired"}),
            json!({"released":false}),
        ),
        (
            "heartbeat",
            json!({"leaseId":"expired"}),
            json!({"alive":false}),
        ),
    ] {
        let reply = request(
            port,
            "POST",
            &format!("/api/heavy-jobs/{path}"),
            &auth,
            Some(&args),
        )
        .await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.json(), result);
    }
    stop(running).await;
}

#[tokio::test]
async fn bridge_acp_ws_preserves_upgrade_status_frames_query_and_disconnect() {
    let env = Env::new();
    let (running, port, _) = host(&env).await;
    let web = format!(
        "Bearer {}",
        env.manifest().unwrap()["bridge"]["token"].as_str().unwrap()
    );
    let desktop =
        Desktop::connect_with_bridge(&running.control, true, Some(desktop_server().await)).await;
    let ws_request = |chat| {
        let mut req = format!("ws://127.0.0.1:{port}/acp/ws/{chat}?afterSeq=23")
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert(header::AUTHORIZATION, web.parse().unwrap());
        req
    };
    let failed = tokio_tungstenite::connect_async(ws_request("missing"))
        .await
        .unwrap_err();
    assert!(
        matches!(failed,tokio_tungstenite::tungstenite::Error::Http(reply) if reply.status()==404)
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(ws_request("mobile-1"))
        .await
        .unwrap();
    let first = tokio::time::timeout(WAIT, socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first, Message::Text("/acp/ws/mobile-1?afterSeq=23".into()));
    for frame in [
        Message::Text("unknown-kind 🦀".into()),
        Message::Binary(vec![0, 255, 1].into()),
    ] {
        socket.send(frame.clone()).await.unwrap();
        assert_eq!(
            tokio::time::timeout(WAIT, socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            frame
        );
    }
    drop(desktop);
    let closed = tokio::time::timeout(WAIT, socket.next())
        .await
        .expect("provider disconnect closes the stream");
    assert!(matches!(
        closed,
        None | Some(Err(_)) | Some(Ok(Message::Close(_)))
    ));
    stop(running).await;
}

#[test]
fn bridge_only_accepts_private_loopback_endpoints() {
    use super::super::bridge_proxy::destination;
    for url in [
        "http://0.0.0.0:80",
        "http://127.0.0.1:0",
        "https://127.0.0.1:321",
        "http://127.0.0.1:321/path",
        "http://localhost:321",
    ] {
        assert!(destination(&BridgeEndpoint {
            url: url.into(),
            token: SECRET.into()
        })
        .is_none());
    }
    assert!(destination(&BridgeEndpoint {
        url: "http://127.0.0.1:321".into(),
        token: String::new()
    })
    .is_none());
}

/// Optional cross-binary acceptance check. Build cc-panes-web first and run
/// with CCPANES_TEST_WEB_BINARY pointing at that build, never a running service.
#[tokio::test]
#[ignore = "requires a built cc-panes-web binary"]
async fn real_web_companion_reaches_the_private_bridge_over_http_and_ws() {
    use cc_panes_core::services::DeviceTokenService;
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::time::timeout;

    let executable = std::env::var_os("CCPANES_TEST_WEB_BINARY").expect("build cc-panes-web first");
    let env = Env::new();
    let (running, _, _) = host(&env).await;
    let desktop =
        Desktop::connect_with_bridge(&running.control, true, Some(desktop_server().await)).await;
    let (_, token) = DeviceTokenService::in_data_dir(env.data_dir())
        .create("test-phone")
        .unwrap();
    let mut web = tokio::process::Command::new(executable)
        .current_dir(env.data_dir())
        .env_clear()
        .env("HOME", env.data_dir())
        .env("CCPANES_CONFIG_DIR", env.data_dir().join("config"))
        .env("RUST_LOG", "cc_panes_web=info")
        .args([
            "--headless",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--db-mode",
            "follower",
            "--data-dir",
        ])
        .arg(env.data_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("launch isolated web companion");
    let mut lines = BufReader::new(web.stdout.take().unwrap()).lines();
    let port: u16 = timeout(WAIT, async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some((_, suffix)) = line.split_once("http://127.0.0.1:") {
                if let Ok(port) = suffix
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap()
                    .parse::<u16>()
                {
                    if port > 0 {
                        return port;
                    }
                }
            }
        }
        panic!("web exited before listening");
    })
    .await
    .expect("web listening");
    let auth = format!("Bearer {token}");
    let path = "/api/acp/chats";
    let response = request(port, "GET", path, &[("Authorization", &auth)], None).await;
    assert_eq!(response.status, 202, "{}", response.body);
    let body = response.json();
    assert_eq!(body["uri"], "/acp/chats");
    assert_eq!(body["origin"], "device%3Atest-phone");
    assert_eq!(body["role"], "proxy");
    let (mut socket, _) = timeout(
        WAIT,
        tokio_tungstenite::connect_async(format!(
            "ws://127.0.0.1:{port}/ws/acp/mobile-1?afterSeq=77&token={token}"
        )),
    )
    .await
    .unwrap()
    .unwrap();
    let first = timeout(WAIT, socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(first.to_text().unwrap(), "/acp/ws/mobile-1?afterSeq=77");
    socket.close(None).await.unwrap();
    drop(desktop);
    let offline = request(port, "GET", path, &[("Authorization", &auth)], None).await;
    assert_eq!(offline.status, 503);
    assert_eq!(offline.json()["code"], "HOST_UNAVAILABLE");
    web.kill().await.unwrap();
    stop(running).await;
}
