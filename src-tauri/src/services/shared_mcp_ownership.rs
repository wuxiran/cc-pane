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
    if let Some(client) = backend.daemon_client().filter(|_| !svc.owns_processes()) {
        let status = client
            .with_timeout(Duration::from_secs(2))
            .status()
            .map_err(|e| e.to_string())?;
        if status.capabilities.iter().any(|cap| cap == CAPABILITY) {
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
    svc.take_local_ownership()?;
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
