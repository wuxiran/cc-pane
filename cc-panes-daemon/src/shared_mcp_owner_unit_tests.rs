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
