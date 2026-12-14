use super::*;
use crate::repository::Database;
use chrono::Duration;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-14T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn owner(id: &str) -> LeaseOwner {
    LeaseOwner {
        id: id.to_string(),
        kind: LeaseOwnerKind::Desktop,
        pid: 1,
        started_at: 0,
        protocol: ORCHESTRATOR_PROTOCOL,
    }
}

/// A clock the test moves by hand (seconds after t0).
#[derive(Clone, Default)]
struct ManualClock(Arc<AtomicI64>);

impl ManualClock {
    fn set(&self, seconds: i64) {
        self.0.store(seconds, Ordering::SeqCst);
    }
    fn clock(&self) -> LeaseClock {
        let offset = self.0.clone();
        Arc::new(move || t0() + Duration::seconds(offset.load(Ordering::SeqCst)))
    }
}

fn service(db: &Arc<Database>, id: &str, clock: &ManualClock) -> LeaseService {
    LeaseService::with_clock(LeaseRepository::new(db.clone()), owner(id), clock.clock())
}

fn file_db(path: &Path) -> Arc<Database> {
    Arc::new(Database::new(path.to_path_buf()).unwrap())
}

#[test]
fn tick_acquires_renews_loses_and_reacquires() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let a = service(&db, "a", &clock);
    let b = service(&db, "b", &clock);

    let LeaseTick::Acquired(grant) = a.tick().unwrap() else {
        panic!("a should acquire");
    };
    assert_eq!(grant.fence.epoch, 1);
    assert_eq!(a.fence(), Some(grant.fence.clone()));
    assert!(matches!(b.tick().unwrap(), LeaseTick::HeldByOther(_)));
    assert_eq!(b.fence(), None);

    clock.set(10);
    assert_eq!(a.tick().unwrap(), LeaseTick::Renewed(grant.fence.clone()));
    clock.set(39);
    assert!(matches!(b.tick().unwrap(), LeaseTick::HeldByOther(_)));

    // a stalls; b takes over once a's last heartbeat (t=10) is 30 s old.
    clock.set(40);
    let LeaseTick::Acquired(b_grant) = b.tick().unwrap() else {
        panic!("b should take over");
    };
    assert_eq!(b_grant.fence.epoch, 2);
    assert!(b_grant.took_over_expired);

    // a wakes up: its heartbeat fails, it reports the loss and drops its fence.
    match a.tick().unwrap() {
        LeaseTick::Lost { previous, holder } => {
            assert_eq!(previous, grant.fence);
            assert_eq!(holder.unwrap().owner_id.as_deref(), Some("b"));
        }
        other => panic!("expected Lost, got {other:?}"),
    }
    assert_eq!(a.fence(), None);
    assert!(!a.holds().unwrap());
    assert!(!a.release().unwrap(), "nothing of a's to release");
    assert!(b.holds().unwrap());

    // b releases cleanly; a comes back at once with a new epoch.
    assert!(b.release().unwrap());
    assert_eq!(b.fence(), None);
    let LeaseTick::Acquired(again) = a.tick().unwrap() else {
        panic!("a should reacquire");
    };
    assert_eq!(again.fence.epoch, 3);
    assert!(again.allows_exclusive_startup());
}

#[test]
fn heartbeat_without_a_lease_does_not_touch_the_row() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let a = service(&db, "a", &clock);
    assert!(!a.heartbeat().unwrap());
    let row = LeaseRepository::new(db)
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap();
    assert_eq!((row.owner_id, row.epoch), (None, 0));
}

/// Two services, two connections, one database file, racing from OS threads.
/// Every round exactly one wins, with epoch + 1, and the other sees it held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_services_race_on_one_file_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let clock = ManualClock::default();
    let a = Arc::new(service(&file_db(&path), "a", &clock));
    let b = Arc::new(service(&file_db(&path), "b", &clock));

    for round in 0..40_i64 {
        // Each round starts with an expired lease (or a released one, on odd rounds).
        clock.set(round * 100);
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let race = |svc: Arc<LeaseService>| {
            let barrier = barrier.clone();
            tokio::task::spawn_blocking(move || {
                barrier.wait();
                svc.acquire().unwrap()
            })
        };
        let (ra, rb) = tokio::join!(race(a.clone()), race(b.clone()));
        let outcomes = [ra.unwrap(), rb.unwrap()];
        let winners: Vec<&LeaseGrant> = outcomes
            .iter()
            .filter_map(|outcome| match outcome {
                AcquireOutcome::Acquired(grant) if !grant.renewed => Some(grant),
                _ => None,
            })
            .collect();
        let renewals = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, AcquireOutcome::Acquired(g) if g.renewed))
            .count();
        let refused = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, AcquireOutcome::HeldByOther(_)))
            .count();
        // The previous round's winner may renew instead of racing; otherwise one
        // new holder and one refusal. Never two new holders.
        assert_eq!(winners.len() + renewals, 1, "round {round}: {outcomes:?}");
        assert_eq!(refused, 1, "round {round}: {outcomes:?}");
        let holder = if a.fence().is_some() { &a } else { &b };
        assert!(holder.holds().unwrap());
        let other = if a.fence().is_some() { &b } else { &a };
        assert_eq!(other.fence(), None);
        if round % 2 == 1 {
            assert!(holder.release().unwrap());
        }
    }

    let row = LeaseRepository::new(file_db(&path))
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap();
    // Every round either moved the lease (epoch + 1) or the holder renewed (same epoch);
    // released rounds always move it next time.
    assert!(row.epoch >= 20 && row.epoch <= 40, "epoch {}", row.epoch);
}

/// Fresh owners every round, so every round is a real handover race; the final
/// epoch counts exactly one winner per round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn racing_newcomers_bump_the_epoch_exactly_once_per_round() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let clock = ManualClock::default();
    let db_a = file_db(&path);
    let db_b = file_db(&path);
    for round in 0..30_i64 {
        clock.set(round * 100);
        let a = Arc::new(service(&db_a, &format!("a{round}"), &clock));
        let b = Arc::new(service(&db_b, &format!("b{round}"), &clock));
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let race = |svc: Arc<LeaseService>| {
            let barrier = barrier.clone();
            tokio::task::spawn_blocking(move || {
                barrier.wait();
                svc.acquire().unwrap()
            })
        };
        let (ra, rb) = tokio::join!(race(a.clone()), race(b.clone()));
        let epochs: Vec<i64> = [ra.unwrap(), rb.unwrap()]
            .into_iter()
            .filter_map(|outcome| match outcome {
                AcquireOutcome::Acquired(grant) => Some(grant.fence.epoch),
                AcquireOutcome::HeldByOther(_) => None,
            })
            .collect();
        assert_eq!(epochs, vec![round + 1], "round {round}");
    }
}

/// The loop ticks at once and then every 10 s; stop joins it and releases.
#[tokio::test(start_paused = true)]
async fn heartbeat_loop_renews_every_interval() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let svc = Arc::new(service(&db, "a", &clock));
    let repo = LeaseRepository::new(db.clone());
    let mut heartbeat = LeaseHeartbeat::spawn(svc.clone(), false);
    heartbeat.first_attempt().await;
    assert_eq!(svc.fence().map(|fence| fence.epoch), Some(1));

    let read = || repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    clock.set(9);
    tokio::time::sleep(std::time::Duration::from_secs(9)).await;
    assert_eq!(read().heartbeat_at, lease_timestamp(t0()));

    clock.set(10);
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(
        read().heartbeat_at,
        lease_timestamp(t0() + Duration::seconds(10))
    );

    assert!(heartbeat.stop_and_release().await.unwrap());
    assert_eq!(read().owner_id, None);
    assert!(read().released_clean);
}

/// The first-attempt signal fires for a refusal too, not only for a success.
#[tokio::test(start_paused = true)]
async fn first_attempt_resolves_when_the_lease_is_held_elsewhere() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let other = service(&db, "other", &clock);
    assert!(matches!(
        other.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    let svc = Arc::new(service(&db, "a", &clock));
    let mut heartbeat = LeaseHeartbeat::spawn(svc.clone(), true);
    heartbeat.first_attempt().await;
    heartbeat.first_attempt().await; // idempotent
    assert_eq!(svc.fence(), None);
    assert!(!heartbeat.stop_and_release().await.unwrap());
    assert!(
        other.holds().unwrap(),
        "stopping leaves the other holder alone"
    );
}

/// Codex should-fix 3: stop must wait for a tick still running on the blocking
/// pool. Here the tick is an acquire stuck behind the database mutex. If stop
/// released without joining it, release would find nothing to release, and the
/// stuck acquire would then take the lease after "shutdown".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_waits_for_an_in_flight_tick_before_releasing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let db = file_db(&path);
    let clock = ManualClock::default();
    let other = service(&file_db(&path), "other", &clock);
    assert!(matches!(
        other.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));

    let svc = Arc::new(service(&db, "a", &clock));
    let mut heartbeat =
        LeaseHeartbeat::spawn_every(svc.clone(), false, std::time::Duration::from_millis(20));
    heartbeat.first_attempt().await;
    assert_eq!(svc.fence(), None);

    // Hold a's connection on the blocking pool, then free the lease elsewhere:
    // a's next tick becomes an acquire that waits on the mutex.
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (unlock_tx, unlock_rx) = std::sync::mpsc::channel::<()>();
    let holder_db = db.clone();
    let holder = tokio::task::spawn_blocking(move || {
        let _guard = holder_db.connection().unwrap();
        locked_tx.send(()).unwrap();
        let _ = unlock_rx.recv();
    });
    tokio::task::spawn_blocking(move || locked_rx.recv().unwrap())
        .await
        .unwrap();
    assert!(other.release().unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let stopping = tokio::spawn(heartbeat.stop_and_release());
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert!(
        !stopping.is_finished(),
        "stop returned with a tick in flight"
    );

    unlock_tx.send(()).unwrap();
    let bounded = std::time::Duration::from_secs(5);
    tokio::time::timeout(bounded, holder)
        .await
        .unwrap()
        .unwrap();
    let released = tokio::time::timeout(bounded, stopping)
        .await
        .expect("stop finished");
    assert!(
        released.unwrap().unwrap(),
        "released the lease the tick took"
    );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let row = LeaseRepository::new(db)
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap();
    assert_eq!(row.owner_id, None, "nothing re-acquired after release");
    assert!(row.released_clean);
}

/// Codex should-fix 6: a fence captured earlier (S4: a dispatch job) is checked
/// as captured. A/1 -> B/2 -> A/3: the stale A/1 fails even though A holds again.
#[test]
fn holds_fence_checks_the_captured_epoch_not_the_cached_one() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let a = service(&db, "a", &clock);
    let b = service(&db, "b", &clock);
    let AcquireOutcome::Acquired(a1) = a.acquire().unwrap() else {
        panic!("a/1");
    };
    assert!(a.holds_fence(&a1.fence).unwrap());
    clock.set(30);
    let AcquireOutcome::Acquired(b2) = b.acquire().unwrap() else {
        panic!("b/2");
    };
    assert!(b.release().unwrap());
    let AcquireOutcome::Acquired(a3) = a.acquire().unwrap() else {
        panic!("a/3");
    };
    assert_eq!((a1.fence.epoch, b2.fence.epoch, a3.fence.epoch), (1, 2, 3));
    assert!(a.holds().unwrap(), "cached fence is A/3");
    assert!(!a.holds_fence(&a1.fence).unwrap(), "captured A/1 is stale");
    assert!(!a.holds_fence(&b2.fence).unwrap());
    assert!(a.holds_fence(&a3.fence).unwrap());
}

/// Codex nit 7: an Err from the database drops the cached fence too (fail closed),
/// and the next tick recovers it as a renewal of the same epoch.
#[test]
fn a_heartbeat_or_acquire_error_drops_the_fence() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let a = service(&db, "a", &clock);
    let break_table = |broken: bool| {
        let sql = if broken {
            "ALTER TABLE orchestration_leases RENAME TO leases_away"
        } else {
            "ALTER TABLE leases_away RENAME TO orchestration_leases"
        };
        db.connection().unwrap().execute_batch(sql).unwrap();
    };

    assert!(matches!(a.acquire().unwrap(), AcquireOutcome::Acquired(_)));
    break_table(true);
    assert!(a.heartbeat().is_err());
    assert_eq!(a.fence(), None, "heartbeat error fails closed");
    break_table(false);

    assert!(matches!(a.acquire().unwrap(), AcquireOutcome::Acquired(_)));
    assert!(a.fence().is_some());
    break_table(true);
    assert!(a.acquire().is_err());
    assert_eq!(a.fence(), None, "acquire error fails closed");
    break_table(false);

    let LeaseTick::Acquired(grant) = a.tick().unwrap() else {
        panic!("tick should re-acquire");
    };
    assert!(grant.renewed);
    assert_eq!(grant.fence.epoch, 1);
}

/// A heartbeat that finds the lease gone drops the cached fence at once, so
/// callers fencing SQL with `fence()` stop using the stale epoch.
#[test]
fn failed_heartbeat_drops_the_fence() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let a = service(&db, "a", &clock);
    let b = service(&db, "b", &clock);
    assert!(matches!(a.acquire().unwrap(), AcquireOutcome::Acquired(_)));
    clock.set(30);
    assert!(matches!(b.acquire().unwrap(), AcquireOutcome::Acquired(_)));
    assert!(!a.heartbeat().unwrap());
    assert_eq!(a.fence(), None);
}

/// Codex should-fix 3: ticks run on the blocking pool. On a single-threaded
/// runtime, a tick stuck behind the database mutex for ~1 s must not stall
/// other tasks (a 50 ms sleep still finishes on time).
#[tokio::test]
async fn a_slow_tick_does_not_block_the_runtime() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder_db = db.clone();
    let holder = tokio::task::spawn_blocking(move || {
        let _guard = holder_db.connection().unwrap();
        locked_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1000));
    });
    tokio::task::spawn_blocking(move || locked_rx.recv().unwrap())
        .await
        .unwrap();

    let svc = Arc::new(service(&db, "a", &clock));
    let mut heartbeat = LeaseHeartbeat::spawn(svc.clone(), false);
    let started = std::time::Instant::now();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        started.elapsed() < std::time::Duration::from_millis(600),
        "runtime was blocked for {:?}",
        started.elapsed()
    );
    holder.await.unwrap();
    heartbeat.first_attempt().await;
    assert!(svc.fence().is_some());
    assert!(heartbeat.stop_and_release().await.unwrap());
}
