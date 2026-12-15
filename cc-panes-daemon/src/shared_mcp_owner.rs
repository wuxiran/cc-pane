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
mod tests {
    use super::*;
    use cc_panes_core::utils::AppPaths;

    fn paths(dir: &tempfile::TempDir) -> AppPaths {
        AppPaths::with_config_dir(
            dir.path().join("config"),
            Some(dir.path().to_string_lossy().into_owned()),
        )
    }

    #[test]
    fn handover_waits_for_release_and_reads_the_final_settings() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(&dir);
        let old = SharedMcpService::new(&paths);
        old.claim_processes().unwrap();
        let mut old = Some(old);
        let next = SharedMcpService::new(&paths);
        let (_tx, shutdown) = watch::channel(false);

        claim_with_grace(&next, &shutdown, HANDOVER_GRACE, |interval| {
            assert!(interval <= RETRY_INTERVAL);
            assert!(!next.owns_processes());
            let draining = old.take().expect("only one retry is needed");
            draining.update_global_config(53200, 53230, 47, 3).unwrap();
            drop(draining);
        })
        .unwrap();
        assert!(old.is_none());
        assert!(next.owns_processes());
        assert_eq!(next.get_config().health_check_interval_secs, 47);
        assert!(SharedMcpService::new(&paths).claim_processes().is_err());
    }

    #[test]
    fn timeout_and_shutdown_do_not_steal_or_defer_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(&dir);
        let old = SharedMcpService::new(&paths);
        old.claim_processes().unwrap();
        let next = SharedMcpService::new(&paths);
        let (tx, shutdown) = watch::channel(false);
        let timeout = claim_with_grace(&next, &shutdown, Duration::ZERO, |_| unreachable!());
        assert!(timeout.unwrap_err().contains("timed out"));
        assert!(!next.owns_processes());
        let stopped = claim_with_grace(&next, &shutdown, HANDOVER_GRACE, |_| {
            tx.send(true).unwrap();
        });
        assert!(stopped.unwrap_err().contains("shutting down"));
        assert!(old.owns_processes());
        drop(old);
        assert!(!next.owns_processes());
        SharedMcpService::new(&paths).claim_processes().unwrap();
    }
}
