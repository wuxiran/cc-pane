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
    SettingsService, SharedMcpService,
};
use serde_json::{json, Value};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

// The desktop waits five seconds for the new manifest. The old daemon may
// stop answering health checks before it drains and releases its file lock.
// Give normal handovers a short grace period, then let the desktop fall back.
const HANDOVER_GRACE: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

fn claim_with_grace(
    service: &SharedMcpService,
    shutdown: &watch::Receiver<bool>,
    budget: Duration,
    mut sleep: impl FnMut(Duration),
) -> Result<(), String> {
    let started = Instant::now();
    loop {
        if *shutdown.borrow() {
            return Err("daemon shutting down during shared MCP handover".into());
        }
        match service.claim_processes() {
            Ok(()) => {
                // The previous owner could still save settings while draining.
                service.load_config();
                return Ok(());
            }
            Err(error) => {
                let remaining = budget.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(format!("shared MCP handover timed out: {error}"));
                }
                sleep(RETRY_INTERVAL.min(remaining));
            }
        }
    }
}

pub fn enable(config: &DaemonConfig, service: Arc<SharedMcpService>) -> Result<(), String> {
    claim_with_grace(
        &service,
        &config.shutdown_signal(),
        HANDOVER_GRACE,
        std::thread::sleep,
    )?;
    config
        .orchestrator()
        .shared_mcp
        .set(service.clone())
        .map_err(|_| "MCP owner already registered".to_string())?;
    service.start_all();
    service.start_health_check();
    Ok(())
}

// The registration lives for the process, even after its service is retired.
// Only the live owner advertises the capability or accepts management requests.
pub fn active(config: &DaemonConfig) -> bool {
    config
        .orchestrator()
        .shared_mcp
        .get()
        .is_some_and(|owner| owner.owns_processes())
}

/// Invoked after settings have been successfully reloaded. Revocation affects
/// only the process owner, never the desktop or an individual host term.
pub fn revoke_if_disabled(config: &DaemonConfig, settings: &SettingsService) {
    let Some(owner) = config.orchestrator().shared_mcp.get() else {
        return;
    };
    if !settings
        .get_settings()
        .orchestrator
        .background
        .effective()
        .shared_mcp
    {
        owner.revoke_daemon_ownership();
    }
}

pub async fn dispatch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(operation): Json<Operation>,
) -> Result<Json<Reply>, (StatusCode, Json<Value>)> {
    authorize(&headers, config.token())?;
    // Recheck at execution time too: a queued operation can outlive the owner.
    let owner = config.orchestrator().shared_mcp.get().cloned();
    match tokio::task::spawn_blocking(move || {
        owner
            .filter(|s| s.owns_processes())
            .map(|s| operation.execute(&s))
    })
    .await
    {
        Ok(None) => Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"daemon does not own shared MCP"})),
        )),
        Ok(Some(Ok(result))) => Ok(Json(result)),
        Ok(Some(Err(error))) => Err((StatusCode::BAD_REQUEST, Json(json!({"error":error})))),
        Err(_) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"shared MCP operation interrupted"})),
        )),
    }
}

#[cfg(test)]
#[path = "shared_mcp_owner_unit_tests.rs"]
mod tests;
