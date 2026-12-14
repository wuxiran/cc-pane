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
/// pool. Here the in-flight tick is the first acquire, parked by the clock hook
/// after it read the (free) row. If stop released without joining it, release
/// would find nothing to release (`Ok(false)`) and the parked acquire would then
/// take the lease after "shutdown".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_waits_for_an_in_flight_tick_before_releasing() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let (svc, mut hook) = hooked_service(&db, "a");
    hook.arm();
    let heartbeat = LeaseHeartbeat::spawn_every(svc.clone(), false, LONG);
    hook.wait_entered().await;

    let mut stopping = tokio::spawn(heartbeat.stop_and_release());
    // Bounded negative check: while the tick is parked, stop cannot finish. (A stop
    // that does not join finishes in microseconds, well inside this window.)
    assert!(
        tokio::time::timeout(NEGATIVE_WINDOW, &mut stopping)
            .await
            .is_err(),
        "stop returned with a tick in flight"
    );
    assert!(hook.is_parked());

    hook.unblock();
    let released = tokio::time::timeout(BOUND, stopping)
        .await
        .expect("stop finished");
    assert!(
        released.unwrap().unwrap(),
        "released the lease the tick took"
    );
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
/// runtime, park the first tick inside its database call and prove another task
/// still runs to completion while the tick is parked. A tick run inline would park
/// the only runtime thread, so the other task could only run after the hook gave
/// up, when `is_parked()` is already false.
#[tokio::test]
async fn a_slow_tick_does_not_block_the_runtime() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let (svc, mut hook) = hooked_service(&db, "a");
    hook.arm();
    let mut heartbeat = LeaseHeartbeat::spawn(svc.clone(), false);
    hook.wait_entered().await;

    let (ran_tx, ran_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = ran_tx.send(());
    });
    tokio::time::timeout(BOUND, ran_rx)
        .await
        .expect("another task ran")
        .unwrap();
    assert!(
        hook.is_parked(),
        "the other task ran while the tick was parked"
    );

    hook.unblock();
    tokio::time::timeout(BOUND, heartbeat.first_attempt())
        .await
        .expect("first attempt finished");
    assert!(svc.fence().is_some());
    assert!(heartbeat.stop_and_release().await.unwrap());
}

const BOUND: std::time::Duration = std::time::Duration::from_secs(5);
const LONG: std::time::Duration = std::time::Duration::from_secs(3600);
/// How long a must-not-finish check waits.
const NEGATIVE_WINDOW: std::time::Duration = std::time::Duration::from_millis(300);
/// How long a parked call waits for `unblock` before giving up.
const PARK_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// A clock that, once armed, parks the next database call that reads it: the call
/// announces itself on `entered`, stays parked until `unblock` (at most
/// [`PARK_LIMIT`]), and `is_parked` tells whether it is still waiting.
struct Hook {
    armed: Arc<std::sync::atomic::AtomicBool>,
    parked: Arc<std::sync::atomic::AtomicBool>,
    entered: tokio::sync::mpsc::UnboundedReceiver<()>,
    release: std::sync::mpsc::Sender<()>,
}

impl Hook {
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }
    fn is_parked(&self) -> bool {
        self.parked.load(Ordering::SeqCst)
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
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let parked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (entered_tx, entered) = tokio::sync::mpsc::unbounded_channel();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let (clock_armed, clock_parked) = (armed.clone(), parked.clone());
    let clock: LeaseClock = Arc::new(move || {
        if clock_armed.swap(false, Ordering::SeqCst) {
            clock_parked.store(true, Ordering::SeqCst);
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv_timeout(PARK_LIMIT);
            clock_parked.store(false, Ordering::SeqCst);
        }
        t0()
    });
    let service = LeaseService::with_clock(LeaseRepository::new(db.clone()), owner(id), clock);
    (
        Arc::new(service),
        Hook {
            armed,
            parked,
            entered,
            release,
        },
    )
}

// --- TermHeartbeat (route B S8): renew-only, loss ends the term ---

fn grant_of(outcome: AcquireOutcome) -> LeaseGrant {
    match outcome {
        AcquireOutcome::Acquired(grant) => grant,
        other => panic!("expected Acquired, got {other:?}"),
    }
}

/// S1's heartbeat re-acquires after a loss and carries on under the new epoch. A term
/// heartbeat must not: after an unclean holder came and went, the term is over and its
/// release (against the captured fence) touches nothing — the newer epoch is never
/// released clean on the old term's say-so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_term_heartbeat_never_reacquires_and_releases_only_its_own_fence() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir.path().join("data.db"));
    let a = Arc::new(LeaseService::new(
        LeaseRepository::new(db.clone()),
        owner("a"),
    ));
    let grant = grant_of(a.acquire().unwrap());
    assert!(grant.allows_exclusive_startup());
    let heartbeat = TermHeartbeat::spawn(
        a.clone(),
        grant.fence.clone(),
        std::time::Duration::from_millis(20),
    );
    let mut lost = heartbeat.lost();

    // Someone takes the row over (expiry rules), then releases unclean.
    let repo = LeaseRepository::new(db.clone());
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE orchestration_leases SET owner_id = 'b', epoch = epoch + 1 WHERE name = ?1",
            [ORCHESTRATION_LEASE_NAME],
        )
        .unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), lost.wait_for(|l| *l))
        .await
        .expect("loss is reported")
        .unwrap();
    let thief = LeaseFence {
        epoch: grant.fence.epoch + 1,
        owner_id: "b".to_string(),
    };
    assert!(repo
        .release_unclean(ORCHESTRATION_LEASE_NAME, &thief, &Utc::now)
        .unwrap());

    // The term heartbeat stays stopped: give it many periods to (wrongly) re-acquire.
    let before = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let after = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    assert_eq!(after, before, "a term heartbeat never re-acquires");
    assert!(after.owner_id.is_none() && !after.released_clean);

    // Clean release against the old fence is a no-op: the unclean state stands.
    assert!(!heartbeat.stop_and_release(true).await.unwrap());
    let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    assert!(!row.released_clean);
    assert_eq!(row.epoch, grant.fence.epoch + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_term_heartbeat_renews_and_releases_its_fence() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir.path().join("data.db"));
    let a = Arc::new(LeaseService::new(
        LeaseRepository::new(db.clone()),
        owner("a"),
    ));
    let grant = grant_of(a.acquire().unwrap());
    let repo = LeaseRepository::new(db.clone());
    let first = repo
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap()
        .heartbeat_at;
    let heartbeat = TermHeartbeat::spawn(
        a.clone(),
        grant.fence.clone(),
        std::time::Duration::from_millis(20),
    );
    let renewed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
            if row.heartbeat_at != first {
                return row;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("renewed");
    assert_eq!(renewed.epoch, grant.fence.epoch);
    assert!(!*heartbeat.lost().borrow());
    assert!(heartbeat.stop_and_release(false).await.unwrap());
    let row = repo.read(ORCHESTRATION_LEASE_NAME).unwrap().unwrap();
    assert!(row.owner_id.is_none() && !row.released_clean);
}

/// 释放只针对任期自己的 fence：即使同一个服务的缓存后来换成了更新的 epoch（例如别处
/// 又用它申请了一次），旧任期的 clean 释放也不能碰新 epoch。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_term_release_ignores_a_newer_cached_fence() {
    let dir = tempfile::tempdir().unwrap();
    let db = file_db(&dir.path().join("data.db"));
    let a = Arc::new(LeaseService::new(
        LeaseRepository::new(db.clone()),
        owner("a"),
    ));
    let first = grant_of(a.acquire().unwrap());
    let heartbeat = TermHeartbeat::spawn(
        a.clone(),
        first.fence.clone(),
        std::time::Duration::from_secs(3600),
    );
    // 本任期的租约被接管又 unclean 释放，然后同一个服务再申请：缓存换成新 epoch。
    {
        let conn = db.connection().unwrap();
        conn.execute(
            "UPDATE orchestration_leases SET owner_id = NULL, epoch = epoch + 1, released_clean = 0
             WHERE name = ?1",
            [ORCHESTRATION_LEASE_NAME],
        )
        .unwrap();
    }
    let newer = grant_of(a.acquire().unwrap());
    assert!(newer.fence.epoch > first.fence.epoch);
    assert_eq!(a.fence(), Some(newer.fence.clone()));

    assert!(
        !heartbeat.stop_and_release(true).await.unwrap(),
        "the old term has nothing to release"
    );
    let row = LeaseRepository::new(db)
        .read(ORCHESTRATION_LEASE_NAME)
        .unwrap()
        .unwrap();
    assert_eq!(row.owner_id.as_deref(), Some("a"));
    assert_eq!(row.epoch, newer.fence.epoch, "the newer epoch is untouched");
}

/// S8b-4: the service remembers whether the grant that opened its holding allowed
/// exclusive startup. A renewal keeps the answer; a new epoch after an unclean
/// release (S1's only release) does not allow it; not holding never does.
#[test]
fn the_opening_grant_decides_exclusive_startup() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let a = service(&db, "a", &clock);
    assert!(!a.holding_allows_exclusive_startup());

    // The seeded row is free and clean: the first ever grant allows it.
    let AcquireOutcome::Acquired(first) = a.acquire().unwrap() else {
        panic!("acquire");
    };
    assert!(first.allows_exclusive_startup());
    assert!(a.holding_allows_exclusive_startup());
    // A renewal (same fence) is not a handover and keeps the opening answer.
    let AcquireOutcome::Acquired(renewal) = a.acquire().unwrap() else {
        panic!("renew");
    };
    assert!(renewal.renewed && !renewal.allows_exclusive_startup());
    assert!(a.holding_allows_exclusive_startup());
    assert!(a.grant_allows_exclusive_startup(&first.fence));

    assert!(a.release_unclean().unwrap());
    assert!(!a.holding_allows_exclusive_startup(), "not holding");
    let AcquireOutcome::Acquired(second) = a.acquire().unwrap() else {
        panic!("reacquire");
    };
    assert_eq!(second.fence.epoch, 2);
    assert!(!a.holding_allows_exclusive_startup());
    assert!(!a.grant_allows_exclusive_startup(&first.fence), "old fence");

    assert!(a.release().unwrap());
    let AcquireOutcome::Acquired(third) = a.acquire().unwrap() else {
        panic!("after a clean release");
    };
    assert!(third.allows_exclusive_startup());
    assert!(a.grant_allows_exclusive_startup(&third.fence));
}

/// S8b-4: the heartbeat calls the acquired hook when a tick acquires the lease
/// after not holding it — not on renewals, not while someone else holds it.
#[tokio::test(start_paused = true)]
async fn the_heartbeat_calls_the_acquired_hook_only_when_it_acquires() {
    use std::sync::atomic::AtomicUsize;
    let db = Arc::new(Database::new_in_memory().unwrap());
    let clock = ManualClock::default();
    let other = service(&db, "other", &clock);
    assert!(matches!(
        other.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    let svc = Arc::new(service(&db, "a", &clock));
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    svc.set_on_acquired(Some(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    })));
    let period = std::time::Duration::from_secs(10);
    let mut heartbeat = LeaseHeartbeat::spawn_every(svc.clone(), true, period);
    heartbeat.first_attempt().await;
    assert_eq!(svc.fence(), None);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "held by another");

    assert!(other.release_unclean().unwrap());
    tokio::time::sleep(period + std::time::Duration::from_millis(500)).await;
    assert!(svc.fence().is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "acquired");

    clock.set(10);
    tokio::time::sleep(period * 3).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "renewals do not call it");
    assert!(heartbeat.stop_and_release_unclean().await.unwrap());
}
