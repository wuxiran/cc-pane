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

/// The loop ticks at once and then every 10 s; aborting it leaves no tick in flight.
#[tokio::test(start_paused = true)]
async fn heartbeat_loop_renews_every_interval() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let svc = Arc::new(service(&db, "a", &clock));
    let repo = LeaseRepository::new(db.clone());
    let task = tokio::spawn(run_lease_heartbeat(svc.clone(), false));
    tokio::task::yield_now().await;
    assert_eq!(svc.fence().map(|fence| fence.epoch), Some(1));

    clock.set(9);
    tokio::time::sleep(std::time::Duration::from_secs(9)).await;
    tokio::task::yield_now().await;
    let read = || repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    assert_eq!(read().heartbeat_at, lease_timestamp(t0()));

    clock.set(10);
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(
        read().heartbeat_at,
        lease_timestamp(t0() + Duration::seconds(10))
    );

    task.abort();
    let _ = task.await;
    assert!(svc.release().unwrap());
    assert_eq!(read().owner_id, None);
    assert!(read().released_clean);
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
