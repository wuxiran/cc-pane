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
