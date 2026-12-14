use super::*;
use cc_panes_core::models::orchestration_lease::ORCHESTRATION_LEASE_NAME;
use cc_panes_core::repository::Database;

fn repo() -> Arc<LeaseRepository> {
    Arc::new(LeaseRepository::new(Arc::new(
        Database::new_fallback().unwrap(),
    )))
}

fn daemon_owner() -> LeaseOwner {
    LeaseOwner {
        id: "daemon-x".into(),
        kind: LeaseOwnerKind::Daemon,
        pid: 9,
        started_at: 0,
        protocol: ORCHESTRATOR_PROTOCOL,
    }
}

fn read(repo: &LeaseRepository) -> cc_panes_core::models::orchestration_lease::LeaseRow {
    repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap()
}

/// Codex should-fix 4: `start_desktop_lease` returns only after the first acquire
/// attempt, so the driver (started right after it) never runs ahead of the lease.
/// No yield between the call and the checks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_lease_is_acquired_before_start_returns_and_released_clean_on_stop() {
    let repo = repo();
    let lease = start_desktop_lease(Some(repo.clone()), desktop_lease_owner(1_234), false)
        .await
        .expect("repo present");
    let fence = lease.service().fence().expect("acquired before returning");
    assert_eq!(fence.epoch, 1);
    assert_eq!(fence.owner_id, cc_panes_core::services::app_instance_id());
    let row = read(&repo);
    assert_eq!(row.owner_id.as_deref(), Some(fence.owner_id.as_str()));
    assert_eq!(row.owner_kind.as_deref(), Some("desktop"));
    assert_eq!(row.pid, Some(i64::from(std::process::id())));
    assert_eq!(row.started_at, Some(1_234));

    lease.stop().await;
    let row = read(&repo);
    assert_eq!(row.owner_id, None);
    assert!(row.released_clean);
    assert_eq!(row.epoch, 1);
}

/// Held by someone else: S1 only logs. start still returns (after the first
/// attempt was refused) and stop leaves the other holder alone, with or without enforce.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lease_held_elsewhere_never_blocks_start() {
    for enforce in [false, true] {
        let repo = repo();
        repo.try_acquire(ORCHESTRATION_LEASE_NAME, &daemon_owner(), &chrono::Utc::now)
            .unwrap();
        let lease = start_desktop_lease(Some(repo.clone()), desktop_lease_owner(1), enforce)
            .await
            .expect("handle even when the lease is taken");
        assert_eq!(lease.service().fence(), None);
        lease.stop().await;
        assert_eq!(
            read(&repo).owner_id.as_deref(),
            Some("daemon-x"),
            "stop leaves it alone"
        );
    }
}

#[tokio::test]
async fn missing_repository_runs_without_a_lease() {
    assert!(start_desktop_lease(None, desktop_lease_owner(1), false)
        .await
        .is_none());
}

/// Codex should-fix 5: cancel (app exit) releases the lease and acks without
/// waiting for the server to drain, and aborts the driver first. `shutdown()`
/// waits for the ack with a bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_releases_the_lease_and_acks_without_waiting_for_the_server() {
    let repo = repo();
    let lease = start_desktop_lease(Some(repo.clone()), desktop_lease_owner(1), false)
        .await
        .unwrap();
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
    let driver = tokio::spawn(std::future::pending::<()>());
    let shutdown =
        spawn_release_on_cancel(Some(lease), cancel_rx, Some(driver.abort_handle()), ack_tx);
    assert!(read(&repo).owner_id.is_some(), "no release before cancel");

    cancel_tx.send(true).unwrap();
    let ack = tokio::task::spawn_blocking(move || wait_release_ack(&ack_rx, RELEASE_ACK_TIMEOUT))
        .await
        .unwrap();
    assert_eq!(ack, ReleaseAck::Released);
    let row = read(&repo);
    assert_eq!(row.owner_id, None);
    assert!(row.released_clean);
    let driver = tokio::time::timeout(Duration::from_secs(5), driver)
        .await
        .expect("driver aborted, not still running");
    assert!(driver.unwrap_err().is_cancelled());
    // The server-stopped path afterwards finds nothing left to release.
    shutdown.finish().await;
    assert_eq!(read(&repo).epoch, 1);
}

/// Server stopped on its own (no cancel): finish releases; no ack is owed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finish_releases_when_the_server_stops_without_cancel() {
    let repo = repo();
    let lease = start_desktop_lease(Some(repo.clone()), desktop_lease_owner(1), false)
        .await
        .unwrap();
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (ack_tx, _ack_rx) = std::sync::mpsc::channel();
    let shutdown = spawn_release_on_cancel(Some(lease), cancel_rx, None, ack_tx);
    shutdown.finish().await;
    assert_eq!(read(&repo).owner_id, None);
}

#[tokio::test]
async fn no_lease_means_shutdown_does_not_wait() {
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
    let shutdown = spawn_release_on_cancel(None, cancel_rx, None, ack_tx);
    shutdown.watcher.await.unwrap();
    assert_eq!(
        wait_release_ack(&ack_rx, Duration::from_secs(5)),
        ReleaseAck::NothingToWaitFor
    );
}

#[test]
fn ack_wait_is_bounded() {
    let (_ack_tx, ack_rx) = std::sync::mpsc::channel::<()>();
    let started = std::time::Instant::now();
    assert_eq!(
        wait_release_ack(&ack_rx, Duration::from_millis(50)),
        ReleaseAck::TimedOut
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// `OrchestratorService::shutdown` sends cancel and then waits (bounded) for the
/// release ack, so a normal exit releases the lease before the process ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_waits_for_the_release_ack() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::new(Some(dir.path().to_string_lossy().into_owned()));
    let service = Arc::new(OrchestratorService::new(&paths));
    let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
    *service.cancel_tx.lock().unwrap() = Some(cancel_tx);
    let (ack_tx, ack_rx) = std::sync::mpsc::channel();
    *service.lease_release_ack.lock().unwrap() = Some(ack_rx);
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let released_by_task = released.clone();
    tokio::spawn(async move {
        cancel_rx.wait_for(|cancelled| *cancelled).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        released_by_task.store(true, std::sync::atomic::Ordering::SeqCst);
        ack_tx.send(()).unwrap();
    });
    let stopping = service.clone();
    let started = std::time::Instant::now();
    tokio::task::spawn_blocking(move || stopping.shutdown())
        .await
        .unwrap();
    assert!(
        released.load(std::sync::atomic::Ordering::SeqCst),
        "shutdown returned before the lease was released"
    );
    assert!(started.elapsed() < RELEASE_ACK_TIMEOUT);
}
