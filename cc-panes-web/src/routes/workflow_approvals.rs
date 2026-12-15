//! Paired devices only. Never relay caller-supplied identity headers, query
//! strings, cookies, or the device bearer to the orchestrator.
use axum::{
    body::Bytes,
    extract::{Extension, State},
    http::{header, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use std::time::Duration;

use crate::{state::AppState, web_auth::DeviceTokenAuth};

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(serde_json::json!({"code":code}))).into_response()
}

fn unavailable() -> Response {
    error(StatusCode::SERVICE_UNAVAILABLE, "HOST_UNAVAILABLE")
}

pub(super) async fn list(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
) -> Response {
    forward(state, device, None).await
}

pub(super) async fn approve(
    State(state): State<AppState>,
    device: Option<Extension<DeviceTokenAuth>>,
    body: Bytes,
) -> Response {
    forward(state, device, Some(body)).await
}

async fn forward(
    state: AppState,
    device: Option<Extension<DeviceTokenAuth>>,
    payload: Option<Bytes>,
) -> Response {
    let Some(record) = device.and_then(|Extension(DeviceTokenAuth(token))| {
        state.web_auth.device_tokens()?.verify(&token)
    }) else {
        return error(StatusCode::UNAUTHORIZED, "DEVICE_TOKEN_REQUIRED");
    };
    if !record.paired {
        return error(StatusCode::FORBIDDEN, "DEVICE_PAIRING_REQUIRED");
    }
    if !state.settings_service.remote_approval_enabled() {
        return error(StatusCode::FORBIDDEN, "REMOTE_APPROVAL_DISABLED");
    }
    let Some((base, bridge)) = state.acp_host.endpoint() else {
        return unavailable();
    };
    let approve = payload.is_some();
    let (method, path) = if approve {
        (Method::POST, "/api/workflow-approvals/approve")
    } else {
        (Method::GET, "/api/workflow-approvals")
    };
    let body = payload.unwrap_or_default();
    let at = chrono::Utc::now().timestamp_millis();
    let proof = record.workflow_approval_proof(&bridge, approve, at, &body);
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(10))
        .build()
    else {
        return unavailable();
    };
    let Ok(reply) = client
        .request(method, format!("{base}{path}"))
        .bearer_auth(bridge)
        .header("x-ccpanes-approval", format!("{}.{at}.{proof}", record.id))
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
    else {
        return unavailable();
    };
    let status = reply.status();
    // Missing/old hosts, a stale manifest or failed bridge authentication
    // should never log a paired client out or be treated as a valid list.
    if !matches!(
        status,
        StatusCode::OK
            | StatusCode::BAD_REQUEST
            | StatusCode::FORBIDDEN
            | StatusCode::CONFLICT
            | StatusCode::SERVICE_UNAVAILABLE
    ) {
        return unavailable();
    }
    let Ok(body) = reply.bytes().await else {
        return unavailable();
    };
    (
        status,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_TYPE, "application/json"),
        ],
        body,
    )
        .into_response()
}
