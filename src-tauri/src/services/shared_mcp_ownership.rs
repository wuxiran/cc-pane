//! Retain the local owner for its lifetime. Followers renegotiate on daemon
//! replacement and retry a contended local lock without publishing an empty map.
use super::{TerminalBackendState, TerminalDaemonControlLink};
use cc_panes_core::services::{shared_mcp_owner::CAPABILITY, SharedMcpService};
use std::{sync::Arc, time::Duration};

fn select(
    svc: &Arc<SharedMcpService>,
    backend: &Arc<TerminalBackendState>,
) -> Result<bool, String> {
    // A user command may have acquired the local lock between retries.
    // Complete initialization even in that case.
    let mut unreachable = None;
    if let Some(client) = backend.daemon_client().filter(|_| !svc.owns_processes()) {
        // An unreachable daemon must not keep shared MCP routed to it. Fall back
        // to the local path: the OS owner lock and the revocation check in
        // `take_local_ownership` still refuse while a live daemon owns it.
        let capable = match client.with_timeout(Duration::from_secs(2)).status() {
            Ok(status) => status.capabilities.iter().any(|cap| cap == CAPABILITY),
            Err(error) => {
                unreachable = Some(error.to_string());
                false
            }
        };
        if capable {
            let source = Arc::downgrade(backend);
            svc.use_daemon(Box::new(move |op| {
                let client = source
                    .upgrade()
                    .and_then(|state| state.daemon_client())
                    .ok_or("Shared MCP daemon disconnected")?;
                client
                    .shared_mcp_operation(op)
                    .map_err(|error| error.to_string())
            }))?;
            return Ok(false);
        }
    }
    svc.take_local_ownership()
        .map_err(|local| match unreachable {
            Some(daemon) => format!("{daemon}; local ownership unavailable: {local}"),
            None => local,
        })?;
    svc.set_on_running_changed(TerminalDaemonControlLink::report_shared_mcp_urls);
    svc.start_all();
    svc.start_health_check();
    TerminalDaemonControlLink::report_shared_mcp_urls(svc.get_running_servers_urls());
    Ok(true)
}

pub(crate) fn start(svc: Arc<SharedMcpService>, backend: Arc<TerminalBackendState>) {
    let mut last = match select(&svc, &backend) {
        Ok(true) => return,
        Ok(false) => None,
        Err(error) => {
            tracing::warn!(%error,"waiting for shared MCP owner");
            Some(error)
        }
    };
    let weak = Arc::downgrade(&svc);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Some(svc) = weak.upgrade() else { break };
            let backend = backend.clone();
            match tauri::async_runtime::spawn_blocking(move || select(&svc, &backend)).await {
                Ok(Ok(true)) => break,
                Ok(Ok(false)) => last = None,
                Ok(Err(error)) => {
                    if last.as_ref() != Some(&error) {
                        tracing::warn!(%error,"shared MCP owner still unavailable");
                    }
                    last = Some(error);
                }
                Err(_) => break,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::{DaemonTerminalBackend, TerminalDaemonClient};
    use cc_panes_core::utils::AppPaths;

    fn dead_daemon() -> Arc<TerminalBackendState> {
        // Port 1 refuses at once: the cached daemon client is dead.
        let client = TerminalDaemonClient::new("127.0.0.1:1", "dead");
        let state = TerminalBackendState::new(Arc::new(DaemonTerminalBackend::new(client.clone())));
        state.try_enable_daemon(client);
        Arc::new(state)
    }

    fn paths(dir: &tempfile::TempDir) -> AppPaths {
        AppPaths::with_config_dir(
            dir.path().join("config"),
            Some(dir.path().join("data").to_string_lossy().to_string()),
        )
    }

    #[test]
    fn an_unreachable_daemon_falls_back_to_local_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let svc = Arc::new(SharedMcpService::new(&paths(&dir)));
        assert_eq!(select(&svc, &dead_daemon()), Ok(true));
        assert!(svc.owns_processes());
        svc.stop_health_check();
        svc.stop_all();
    }

    #[test]
    fn an_unreachable_daemon_never_takes_a_lock_another_owner_holds() {
        let dir = tempfile::tempdir().unwrap();
        let owner = SharedMcpService::new(&paths(&dir));
        owner.take_local_ownership().unwrap();
        let svc = Arc::new(SharedMcpService::new(&paths(&dir)));
        let error = select(&svc, &dead_daemon()).unwrap_err();
        assert!(error.contains("local ownership unavailable"), "{error}");
        assert!(!svc.owns_processes());
    }
}
