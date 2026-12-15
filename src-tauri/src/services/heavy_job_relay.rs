//! A desktop taking the orchestrator port back from a live daemon must use
//! the same slot table. Never retry a mutating operation on a second allocator.
use super::{HeavyJobGateState, TerminalBackendState};
use axum::{
    body::to_bytes,
    extract::{Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use cc_panes_core::services::{
    heavy_job_wire::{OWNER_CAPABILITY, PRIVATE_PATH},
    TerminalDaemonClient,
};
use std::{sync::Arc, time::Duration};

pub fn desktop_router(gate: Arc<HeavyJobGateState>, backend: Arc<TerminalBackendState>) -> Router {
    let app = super::heavy_job_routes::router(gate.clone());
    app.layer(middleware::from_fn_with_state((gate, backend), relay))
}

async fn relay(
    State((gate, backend)): State<(Arc<HeavyJobGateState>, Arc<TerminalBackendState>)>,
    request: Request,
    next: Next,
) -> Response {
    let Some(client) = backend.daemon_client() else {
        return next.run(request).await;
    };
    if !gate.authorized(request.headers()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let probe = client.clone().with_timeout(Duration::from_secs(2));
    match tokio::task::spawn_blocking(move || probe.status()).await {
        Ok(Ok(status))
            if !status
                .capabilities
                .iter()
                .any(|cap| cap == OWNER_CAPABILITY) =>
        {
            next.run(request).await
        }
        Ok(Ok(_)) => forward(client, request).await,
        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn forward(client: TerminalDaemonClient, request: Request) -> Response {
    let path = request.uri().path();
    let path = path.strip_prefix("/api/heavy-jobs").unwrap_or(path);
    let path = match path {
        "" | "/" => "/",
        "/acquire" => "/acquire",
        "/heartbeat" => "/heartbeat",
        "/release" => "/release",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let method = request.method().clone();
    let Ok(body) = to_bytes(request.into_body(), 2 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(http) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(33))
        .build()
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(reply) = http
        .request(
            method,
            format!("http://{}{PRIVATE_PATH}{path}", client.addr()),
        )
        .bearer_auth(client.token())
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let status = reply.status();
    match reply.bytes().await {
        Ok(body) => (status, [("content-type", "application/json")], body).into_response(),
        Err(_) => StatusCode::BAD_GATEWAY.into_response(),
    }
}
