//! Authenticated heavy-job endpoints shared by both orchestrator hosts.
use crate::token::OrchestratorToken;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use cc_panes_core::services::heavy_job_runtime::{
    HeavyJobEnvironment, HeavyJobRuntime, LONG_POLL_MAX,
};
use cc_panes_core::services::heavy_job_wire::{AcquireBody, HeartbeatBody, ReleaseBody};
use std::{sync::Arc, time::Duration};

use cc_panes_core::services::heavy_job_gate::{AcquireOutcome, AcquireRequest};

pub struct HeavyJobGateState {
    token: OrchestratorToken,
    runtime: Arc<HeavyJobRuntime>,
}
impl HeavyJobGateState {
    pub fn new(token: impl Into<OrchestratorToken>, env: Arc<dyn HeavyJobEnvironment>) -> Self {
        Self::with_long_poll(token, env, LONG_POLL_MAX)
    }
    pub fn with_long_poll(
        token: impl Into<OrchestratorToken>,
        env: Arc<dyn HeavyJobEnvironment>,
        long_poll_max: Duration,
    ) -> Self {
        Self::for_runtime(
            token.into(),
            Arc::new(HeavyJobRuntime::new(env, long_poll_max)),
        )
    }
    pub fn for_runtime(token: OrchestratorToken, runtime: Arc<HeavyJobRuntime>) -> Self {
        Self { token, runtime }
    }
    pub fn start_reaper(
        &self,
        spawn: impl FnOnce(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>),
    ) {
        self.runtime.spawn_reaper(spawn);
    }
    pub fn authorized(&self, headers: &HeaderMap) -> bool {
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|token| self.token.matches(token))
    }
}

pub fn router(state: Arc<HeavyJobGateState>) -> Router {
    Router::new()
        .route("/", get(handle_list))
        .route("/acquire", post(handle_acquire))
        .route("/release", post(handle_release))
        .route("/heartbeat", post(handle_heartbeat))
        .with_state(state)
}

fn unauthorized() -> axum::response::Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "error": "Invalid or missing Bearer token" })),
    )
        .into_response()
}

fn outcome_json(outcome: &AcquireOutcome) -> serde_json::Value {
    match outcome {
        AcquireOutcome::Granted(lease) => serde_json::json!({
            "outcome": "granted",
            "leaseId": lease.id,
            "sessionId": lease.session_id,
            "target": lease.target.as_str(),
            "forced": lease.forced,
        }),
        AcquireOutcome::Queued { position, total } => serde_json::json!({
            "outcome": "queued",
            "position": position,
            "total": total,
        }),
        AcquireOutcome::Passthrough(reason) => serde_json::json!({
            "outcome": "passthrough",
            "reason": reason,
        }),
    }
}

async fn handle_acquire(
    headers: HeaderMap,
    State(state): State<Arc<HeavyJobGateState>>,
    Json(body): Json<AcquireBody>,
) -> axum::response::Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    if body.session_id.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "sessionId is required" })),
        )
            .into_response();
    }
    let cmd_normalized = body
        .label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(cc_panes_core::services::heavy_command_normalize::redact)
        .unwrap_or_else(|| cc_panes_core::services::heavy_command_normalize::normalize(&body.cmd));
    let request = AcquireRequest {
        session_id: body.session_id.trim().to_string(),
        cmd_normalized,
        priority: body.priority.unwrap_or(1),
    };
    let outcome = state.runtime.acquire(request, body.wait).await;
    Json(outcome_json(&outcome)).into_response()
}

async fn handle_release(
    headers: HeaderMap,
    State(state): State<Arc<HeavyJobGateState>>,
    Json(body): Json<ReleaseBody>,
) -> axum::response::Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let released = state
        .runtime
        .release(&body.lease_id, body.exit_code, body.duration_ms);
    Json(serde_json::json!({ "released": released })).into_response()
}

async fn handle_heartbeat(
    headers: HeaderMap,
    State(state): State<Arc<HeavyJobGateState>>,
    Json(body): Json<HeartbeatBody>,
) -> axum::response::Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let alive = state.runtime.heartbeat(&body.lease_id);
    Json(serde_json::json!({ "alive": alive })).into_response()
}

async fn handle_list(
    headers: HeaderMap,
    State(state): State<Arc<HeavyJobGateState>>,
) -> axum::response::Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let snapshot = state.runtime.snapshot();
    Json(snapshot).into_response()
}
