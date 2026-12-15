//! S11. One HTTP/1 connection per request, only to the primary desktop's
//! private loopback listener. No environment proxy, redirects or retries.
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::Duration;

use axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use cc_panes_api::control::{BridgeEndpoint, BRIDGE_ROLE_HEADER};
use cc_panes_core::services::heavy_job_gate::{GateConfig, HeavyJobGate};
use cc_panes_orchestrator::service::transport_router::BridgeSubRouters;
use cc_panes_orchestrator::token::OrchestratorToken;
use hyper_util::rt::TokioIo;
use serde_json::json;
use tokio::time::timeout;
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::orchestrator_control::OrchestratorControl;

const HEAVY: &str = "/api/heavy-jobs";
const ORIGIN: &str = "x-ccpanes-origin";
const BODY_LIMIT: usize = 10 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
// ACP engine start can take up to 180 s; cc-panes-web waits 240 s.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(235);

#[derive(Clone)]
struct Proxy {
    control: Arc<OrchestratorControl>,
    session: OrchestratorToken,
    bridge: OrchestratorToken,
}

pub(super) fn routes(
    control: Arc<OrchestratorControl>,
    session: OrchestratorToken,
    bridge: OrchestratorToken,
) -> BridgeSubRouters {
    let proxy = Proxy {
        control,
        session,
        bridge,
    };
    let mount = |prefix: &'static str| {
        let proxy = proxy.clone();
        Router::new().fallback(move |request: Request| proxy.clone().handle(prefix, request))
    };
    BridgeSubRouters {
        acp: mount("/acp"),
        mesh: mount("/mesh"),
        automations: mount("/automations"),
        provider_export: mount("/provider-export"),
        heavy_jobs: mount(HEAVY),
    }
}

/// A native-only bot is still served by the desktop. Reuse the same
/// validated endpoint and the same role/header rewriting as the other mounts.
pub(super) async fn native_mesh(
    control: Arc<OrchestratorControl>,
    session: OrchestratorToken,
    bridge: OrchestratorToken,
    request: Request,
) -> Response {
    Proxy {
        control,
        session,
        bridge,
    }
    .handle("/mesh", request)
    .await
}

fn unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"code": "HOST_UNAVAILABLE",
        "message": "The desktop bridge is unavailable"})),
    )
        .into_response()
}

/// The desktop emits exactly this shape. Never resolve host names or use a
/// supplied authority/path. Never send either public token to the private port.
pub(super) fn destination(endpoint: &BridgeEndpoint) -> Option<SocketAddrV4> {
    let port = endpoint.url.strip_prefix("http://127.0.0.1:")?;
    if !port.bytes().all(|b| b.is_ascii_digit())
        || endpoint.token.len() != 32
        || !endpoint.token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let port = port.parse().ok()?;
    (port != 0).then_some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
}

impl Proxy {
    async fn handle(self, prefix: &'static str, request: Request) -> Response {
        let token = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|token| !token.is_empty());
        let proxy = match token {
            Some(token) if prefix != HEAVY && self.bridge.matches(token) => true,
            Some(token) if self.session.matches(token) => false,
            _ => {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "Invalid or missing Bearer token"})),
                )
                    .into_response()
            }
        };
        let Some((endpoint, disconnected)) = self.control.providers().primary_bridge() else {
            return offline(prefix, request).await;
        };
        let Some(addr) = destination(&endpoint) else {
            return offline(prefix, request).await;
        };
        tokio::select! {
            biased;
            _ = disconnected.cancelled() => unavailable(),
            result = timeout(REQUEST_TIMEOUT, forward(prefix, request, proxy, addr, endpoint.token, disconnected.clone())) => {
                result.ok().and_then(Result::ok).unwrap_or_else(unavailable)
            }
        }
    }
}

async fn forward(
    prefix: &'static str,
    mut request: Request,
    proxy: bool,
    addr: SocketAddrV4,
    secret: String,
    disconnected: CancellationToken,
) -> anyhow::Result<Response> {
    // nest_service strips the mount but leaves the encoded suffix + query.
    let suffix = request.uri().path_and_query().map_or("/", |v| v.as_str());
    let websocket = prefix == "/acp"
        && request.uri().path().starts_with("/ws/")
        && request.method() == Method::GET
        && request
            .headers()
            .get(header::UPGRADE)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && request
            .headers()
            .get(header::CONNECTION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case("upgrade"))
            });
    let mut bearer = HeaderValue::from_str(&format!("Bearer {secret}"))?;
    bearer.set_sensitive(true);
    // Copy only headers used by these subrouters. Never accept the private
    // caller role, Host, connection framing or cookies from the public request.
    let mut outgoing = hyper::Request::builder()
        .method(request.method())
        .uri(format!("{prefix}{suffix}"))
        .header(header::HOST, addr.to_string())
        .header(header::AUTHORIZATION, bearer)
        .header(BRIDGE_ROLE_HEADER, if proxy { "proxy" } else { "session" });
    for header in [header::CONTENT_TYPE, header::ACCEPT] {
        if let Some(value) = request.headers().get(&header) {
            outgoing = outgoing.header(header, value);
        }
    }
    if let Some(value) = request.headers().get(ORIGIN).filter(|_| proxy) {
        outgoing = outgoing.header(ORIGIN, value);
    }
    let client_upgrade = if websocket {
        outgoing = outgoing
            .header(header::CONNECTION, "Upgrade")
            .header(header::UPGRADE, "websocket");
        for header in [
            header::SEC_WEBSOCKET_KEY,
            header::SEC_WEBSOCKET_VERSION,
            header::SEC_WEBSOCKET_PROTOCOL,
        ] {
            if let Some(value) = request.headers().get(&header) {
                outgoing = outgoing.header(header, value);
            }
        }
        Some(hyper::upgrade::on(&mut request))
    } else {
        outgoing = outgoing.header(header::CONNECTION, "close");
        None
    };
    let body = match to_bytes(request.into_body(), BODY_LIMIT).await {
        Ok(body) => body,
        Err(_) => return Ok(StatusCode::PAYLOAD_TOO_LARGE.into_response()),
    };
    let socket = timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect(addr)).await??;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(socket)).await?;
    // Aborting a pending request also closes its upstream connection.
    let driver = AbortOnDropHandle::new(tokio::spawn(conn.with_upgrades()));
    let mut response = sender
        .send_request(outgoing.body(Body::from(body))?)
        .await?;
    let upgraded = response.status() == StatusCode::SWITCHING_PROTOCOLS;
    if upgraded {
        let Some(client) = client_upgrade else {
            return Ok(unavailable());
        };
        let upstream = hyper::upgrade::on(&mut response);
        tokio::spawn(async move {
            let relay = async move {
                if let Ok((client, desktop)) = tokio::try_join!(client, upstream) {
                    let _ = tokio::io::copy_bidirectional(
                        &mut TokioIo::new(client),
                        &mut TokioIo::new(desktop),
                    )
                    .await;
                }
            };
            tokio::select! {
                _ = disconnected.cancelled() => {}
                _ = relay => {}
            }
        });
    } else {
        response.headers_mut().remove(header::CONNECTION);
        response.headers_mut().remove(header::UPGRADE);
    }
    response.headers_mut().remove(header::TRANSFER_ENCODING);
    // Allow a successful response body (or the WS upgrade) to finish streaming.
    drop(driver.detach());
    Ok(response.map(Body::new))
}

/// No desktop => same wire contract as DisabledHeavyJobEnvironment. Never
/// synthesize success for an ambiguous in-flight acquire after a disconnect.
async fn offline(prefix: &str, request: Request) -> Response {
    if prefix != HEAVY {
        return unavailable();
    }
    let path = request.uri().path();
    if path == "/" && matches!(*request.method(), Method::GET | Method::HEAD) {
        let gate = HeavyJobGate::new(GateConfig::disabled());
        return Json(gate.snapshot(std::time::Instant::now())).into_response();
    }
    if !matches!(path, "/acquire" | "/release" | "/heartbeat" | "/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if path == "/" || *request.method() != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    use axum::extract::FromRequest;
    use cc_panes_api::heavy_jobs::{AcquireBody, HeartbeatBody, ReleaseBody};
    match path {
        "/acquire" => match Json::<AcquireBody>::from_request(request, &()).await {
            Ok(Json(body)) if body.session_id.trim().is_empty() => (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"sessionId is required"})),
            )
                .into_response(),
            Ok(_) => {
                Json(json!({"outcome":"passthrough", "reason":"gate disabled"})).into_response()
            }
            Err(error) => error.into_response(),
        },
        "/release" => match Json::<ReleaseBody>::from_request(request, &()).await {
            Ok(_) => Json(json!({"released":false})).into_response(),
            Err(error) => error.into_response(),
        },
        _ => match Json::<HeartbeatBody>::from_request(request, &()).await {
            Ok(_) => Json(json!({"alive":false})).into_response(),
            Err(error) => error.into_response(),
        },
    }
}
