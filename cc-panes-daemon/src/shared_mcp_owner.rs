//! Shared MCP processes follow the PTY daemon's lifetime, not an individual
//! orchestrator term. Only the authenticated private daemon API manages them.
use crate::server::{authorize, DaemonConfig};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use cc_panes_core::services::{
    shared_mcp_owner::{Operation, Reply},
    SharedMcpService,
};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn enable(config: &DaemonConfig, service: Arc<SharedMcpService>) -> Result<(), String> {
    service.claim_processes()?;
    config
        .orchestrator()
        .shared_mcp
        .set(service.clone())
        .map_err(|_| "MCP owner already registered".to_string())?;
    service.start_all();
    service.start_health_check();
    Ok(())
}

pub async fn dispatch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(operation): Json<Operation>,
) -> Result<Json<Reply>, (StatusCode, Json<Value>)> {
    authorize(&headers, config.token())?;
    let Some(owner) = config.orchestrator().shared_mcp.get().cloned() else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"daemon does not own shared MCP"})),
        ));
    };
    match tokio::task::spawn_blocking(move || operation.execute(&owner)).await {
        Ok(Ok(result)) => Ok(Json(result)),
        Ok(Err(error)) => Err((StatusCode::BAD_REQUEST, Json(json!({"error":error})))),
        Err(_) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"shared MCP operation interrupted"})),
        )),
    }
}
