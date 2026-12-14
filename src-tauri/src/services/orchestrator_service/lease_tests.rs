//! Desktop lease lifecycle (docs/123 §8.2). Every wait is bounded and every
//! interleaving is forced with explicit hooks: no sleeps, nothing can hang.
use super::*;
use cc_panes_core::models::orchestration_lease::{LeaseRow, ORCHESTRATION_LEASE_NAME};
use cc_panes_core::repository::Database;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const BOUND: Duration = Duration::from_secs(5);
const LONG: Duration = Duration::from_secs(3600);

fn database() -> Arc<Database> {
    Arc::new(Database::new_fallback().unwrap())
}

fn read(db: &Arc<Database>) -> LeaseRow {
    LeaseRepository::new(db.clone())
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap()
}

/// A clock that, once armed, parks the next database call that reads it: the
/// call announces itself on `entered` and waits for `release` (at most 10 s).
struct Hook {
    armed: Arc<AtomicBool>,
    entered: tokio::sync::mpsc::UnboundedReceiver<()>,
    release: std::sync::mpsc::Sender<()>,
}

impl Hook {
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
    async fn wait_entered(&mut self) {
        tokio::time::timeout(BOUND, self.entered.recv())
            .await
            .expect("hooked call reached the clock")
            .unwrap();
    }
    fn unblock(&self) {
        let _ = self.release.send(());
    }
}

fn hooked_service(db: &Arc<Database>, id: &str) -> (Arc<LeaseService>, Hook) {
    let armed = Arc::new(AtomicBool::new(false));
    let (entered_tx, entered) = tokio::sync::mpsc::unbounded_channel();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    let clock_armed = armed.clone();
    let clock: cc_panes_core::services::LeaseClock = Arc::new(move || {
        if clock_armed.swap(false, Ordering::SeqCst) {
            let _ = entered_tx.send(());
            let _ = release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
        }
        chrono::Utc::now()
    });
    let mut owner = desktop_lease_owner(1);
    owner.id = id.to_string();
    let service = Arc::new(LeaseService::with_clock(
        LeaseRepository::new(db.clone()),
        owner,
        clock,
    ));
    (
        service,
        Hook {
            armed,
            entered,
            release,
        },
    )
}

async fn first_attempt_done(run: &DesktopLeaseRun) {
    let mut signal = run.first_attempt();
    tokio::time::timeout(BOUND, signal.wait_for(|done| *done))
        .await
        .expect("first attempt finished")
        .unwrap();
}

fn recording_spawn(spawned: &Arc<AtomicBool>) -> impl FnOnce() -> Option<JoinHandle<()>> {
    let spawned = spawned.clone();
    move || {
        spawned.store(true, Ordering::SeqCst);
        Some(tokio::spawn(std::future::pending::<()>()))
    }
}

async fn bounded<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(BOUND, future)
        .await
        .expect("finished in time")
}

/// Codex round 2 #3: a blocked first acquire must not delay serving. The lease
/// starts without waiting; an HTTP probe succeeds while the acquire is parked,
/// and only the driver waits for the attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn serving_is_not_delayed_by_a_blocked_first_acquire() {
    let db = database();
    let (service, mut hook) = hooked_service(&db, "desktop");
    let (cancel_tx, cancel) = watch::channel(false);
    hook.arm();
    let run = start_lease_run(service, false, LONG, BOUND, cancel.clone());
    let spawned = Arc::new(AtomicBool::new(false));
    let mut gate = spawn_gated_driver(
        Some(run.first_attempt()),
        cancel.clone(),
        LONG,
        recording_spawn(&spawned),
    );
    hook.wait_entered().await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().route("/", axum::routing::get(|| async { "ready" }));
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let response = bounded(async {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: probe\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut body = String::new();
        stream.read_to_string(&mut body).await.unwrap();
        body
    })
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        !*run.first_attempt().borrow(),
        "probe answered during the acquire"
    );
    assert!(
        !spawned.load(Ordering::SeqCst),
        "driver waits for the attempt"
    );

    hook.unblock();
    first_attempt_done(&run).await;
    bounded(gate.settled()).await;
    assert!(spawned.load(Ordering::SeqCst));
    assert_eq!(read(&db).owner_id.as_deref(), Some("desktop"));

    cancel_tx.send(true).unwrap();
    gate.close();
    assert_eq!(bounded(run.finish()).await, LeaseExit::Released);
    server.abort();
}

/// Codex round 2 #4: cancel while the first acquire is parked: the driver is never
/// started, even after the attempt completes; the lease still ends unclean-released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_during_the_first_acquire_skips_the_driver() {
    let db = database();
    let (service, mut hook) = hooked_service(&db, "desktop");
    let (cancel_tx, cancel) = watch::channel(false);
    hook.arm();
    let run = start_lease_run(service, false, LONG, BOUND, cancel.clone());
    let spawned = Arc::new(AtomicBool::new(false));
    let mut gate = spawn_gated_driver(
        Some(run.first_attempt()),
        cancel.clone(),
        LONG,
        recording_spawn(&spawned),
    );
    hook.wait_entered().await;

    cancel_tx.send(true).unwrap();
    bounded(gate.settled()).await;
    assert!(!spawned.load(Ordering::SeqCst), "no driver after cancel");

    hook.unblock();
    assert_eq!(bounded(run.finish()).await, LeaseExit::Released);
    assert!(!spawned.load(Ordering::SeqCst));
    let row = read(&db);
    assert_eq!(row.owner_id, None);
    assert!(!row.released_clean, "S1 never claims a drain");
}

/// Codex round 2: cancel and server completion fire together while a heartbeat is
/// parked on the database. One task owns the lease: it waits for the in-flight
/// heartbeat, releases exactly once, and reports Released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_racing_server_completion_with_a_blocked_heartbeat() {
    let db = database();
    let (service, mut hook) = hooked_service(&db, "desktop");
    let (cancel_tx, cancel) = watch::channel(false);
    let run = start_lease_run(
        service.clone(),
        false,
        Duration::from_millis(5),
        BOUND,
        cancel,
    );
    first_attempt_done(&run).await;
    let epoch = service.fence().expect("acquired").epoch;
    hook.arm();
    hook.wait_entered().await; // a heartbeat is now parked inside the database call

    cancel_tx.send(true).unwrap();
    let finishing = tokio::spawn(run.finish());
    hook.unblock();
    assert_eq!(bounded(finishing).await.unwrap(), LeaseExit::Released);
    let row = read(&db);
    assert_eq!(row.owner_id, None);
    assert!(!row.released_clean);
    assert_eq!(row.epoch, epoch, "released once, nothing re-acquired");
    assert_eq!(service.fence(), None);
}

/// Cancel alone (app exit) releases at once, without waiting for the server to
/// stop draining.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_alone_releases_before_the_server_stops() {
    let db = database();
    let (service, _hook) = hooked_service(&db, "desktop");
    let (cancel_tx, cancel) = watch::channel(false);
    let run = start_lease_run(service, false, LONG, BOUND, cancel);
    first_attempt_done(&run).await;
    cancel_tx.send(true).unwrap();
    assert_eq!(
        bounded(run.ended_without_finish()).await,
        LeaseExit::Released
    );
    let row = read(&db);
    assert_eq!((row.owner_id, row.released_clean), (None, false));
}

/// Server stops on its own (no cancel): finish triggers the release.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_completion_alone_releases_unclean() {
    let db = database();
    let (service, _hook) = hooked_service(&db, "desktop");
    let (_cancel_tx, cancel) = watch::channel(false);
    let run = start_lease_run(service, false, LONG, BOUND, cancel);
    first_attempt_done(&run).await;
    assert_eq!(bounded(run.finish()).await, LeaseExit::Released);
    let row = read(&db);
    assert_eq!((row.owner_id, row.released_clean), (None, false));
}

/// A database error during release is reported as Failed, not as released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_release_reports_failed() {
    let db = database();
    let (service, _hook) = hooked_service(&db, "desktop");
    let (_cancel_tx, cancel) = watch::channel(false);
    let run = start_lease_run(service, false, LONG, BOUND, cancel);
    first_attempt_done(&run).await;
    db.connection()
        .unwrap()
        .execute_batch("ALTER TABLE orchestration_leases RENAME TO leases_away")
        .unwrap();
    assert!(matches!(bounded(run.finish()).await, LeaseExit::Failed(_)));
}

/// Held by someone else: S1 still serves and starts the driver; exit reports
/// NotOwned and leaves the other holder alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lease_held_elsewhere_reports_not_owned() {
    let db = database();
    let (other, _other_hook) = hooked_service(&db, "daemon-x");
    assert!(other.acquire().is_ok());
    let (service, _hook) = hooked_service(&db, "desktop");
    let (_cancel_tx, cancel) = watch::channel(false);
    let run = start_lease_run(service.clone(), true, LONG, BOUND, cancel.clone());
    let spawned = Arc::new(AtomicBool::new(false));
    let mut gate = spawn_gated_driver(
        Some(run.first_attempt()),
        cancel,
        LONG,
        recording_spawn(&spawned),
    );
    first_attempt_done(&run).await;
    bounded(gate.settled()).await;
    assert!(spawned.load(Ordering::SeqCst), "S1 never blocks the driver");
    assert_eq!(service.fence(), None);
    gate.close();
    assert_eq!(bounded(run.finish()).await, LeaseExit::NotOwned);
    assert_eq!(read(&db).owner_id.as_deref(), Some("daemon-x"));
}

/// A release stuck in the database past the bound reports Timeout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_release_reports_timeout() {
    let db = database();
    let (service, mut hook) = hooked_service(&db, "desktop");
    let (_cancel_tx, cancel) = watch::channel(false);
    let run = start_lease_run(service, false, LONG, Duration::from_millis(200), cancel);
    first_attempt_done(&run).await;
    hook.arm();
    let finishing = tokio::spawn(run.finish());
    hook.wait_entered().await;
    assert_eq!(bounded(finishing).await.unwrap(), LeaseExit::Timeout);
    hook.unblock();
}

#[tokio::test]
async fn missing_repository_runs_without_a_lease() {
    let (_cancel_tx, cancel) = watch::channel(false);
    assert!(start_desktop_lease(None, desktop_lease_owner(1), false, cancel).is_none());
}

/// A gate closed before its first attempt finished never spawns the driver.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_gate_never_spawns_a_late_driver() {
    let (_cancel_tx, cancel) = watch::channel(false);
    let (first_tx, first) = watch::channel(false);
    let spawned = Arc::new(AtomicBool::new(false));
    let mut gate = spawn_gated_driver(Some(first), cancel, LONG, recording_spawn(&spawned));
    gate.close();
    // The aborted waiter may already have dropped its receiver.
    let _ = first_tx.send(true);
    bounded(gate.settled()).await;
    assert!(!spawned.load(Ordering::SeqCst));
}

/// Without a lease the driver starts at once, and closing the gate aborts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_the_gate_aborts_a_running_driver() {
    let (_cancel_tx, cancel) = watch::channel(false);
    let (started_tx, started_rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = oneshot::channel::<()>();
    let mut gate = spawn_gated_driver(None, cancel, LONG, move || {
        Some(tokio::spawn(async move {
            let _guard = DropSignal(Some(done_tx));
            // Startup handshake: the guard exists before the test may close the gate,
            // so an abort always drops it (and signals) instead of dropping `done_tx` raw.
            let _ = started_tx.send(());
            std::future::pending::<()>().await;
        }))
    });
    bounded(gate.settled()).await;
    bounded(started_rx).await.expect("driver started");
    gate.close();
    bounded(done_rx).await.expect("driver was aborted");
}

struct DropSignal(Option<oneshot::Sender<()>>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(done) = self.0.take() {
            let _ = done.send(());
        }
    }
}
