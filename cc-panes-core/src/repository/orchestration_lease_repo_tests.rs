use super::*;
use chrono::Duration;
use rusqlite::params;

const NAME: &str = ORCHESTRATION_LEASE_NAME;

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-14T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn owner(id: &str) -> LeaseOwner {
    LeaseOwner {
        id: id.to_string(),
        kind: LeaseOwnerKind::Desktop,
        pid: 42,
        started_at: 1_000,
        protocol: ORCHESTRATOR_PROTOCOL,
    }
}

fn repo() -> LeaseRepository {
    LeaseRepository::new(Arc::new(Database::new_in_memory().unwrap()))
}

fn grant(outcome: AcquireOutcome) -> LeaseGrant {
    match outcome {
        AcquireOutcome::Acquired(grant) => grant,
        other => panic!("expected Acquired, got {other:?}"),
    }
}

fn held(outcome: AcquireOutcome) -> LeaseRow {
    match outcome {
        AcquireOutcome::HeldByOther(row) => row,
        other => panic!("expected HeldByOther, got {other:?}"),
    }
}

#[test]
fn migration_seeds_a_free_clean_row() {
    let row = repo().read(NAME).unwrap().unwrap();
    assert_eq!(row.owner_id, None);
    assert_eq!(row.epoch, 0);
    assert!(row.released_clean);
    assert_eq!(row.heartbeat_at, "1970-01-01T00:00:00.000000Z");
}

#[test]
fn first_acquire_takes_the_seeded_row_with_a_clean_handover() {
    let repo = repo();
    let first = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    assert_eq!(first.fence.epoch, 1);
    assert!(!first.renewed && !first.took_over_expired);
    assert!(first.previous_released_clean);
    assert!(first.allows_exclusive_startup());

    let row = repo.read(NAME).unwrap().unwrap();
    assert_eq!(row.owner_id.as_deref(), Some("a"));
    assert_eq!(row.owner_kind.as_deref(), Some("desktop"));
    assert_eq!(row.pid, Some(42));
    assert_eq!(row.started_at, Some(1_000));
    assert_eq!(row.protocol, ORCHESTRATOR_PROTOCOL);
    assert_eq!(row.heartbeat_at, lease_timestamp(t0()));
    assert!(!row.released_clean, "acquire clears released_clean");
}

#[test]
fn live_lease_is_refused_and_same_owner_renews_without_a_new_epoch() {
    let repo = repo();
    grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());

    let row = held(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(29))
            .unwrap(),
    );
    assert_eq!(row.owner_id.as_deref(), Some("a"));

    let again = grant(
        repo.try_acquire(NAME, &owner("a"), &|| t0() + Duration::seconds(5))
            .unwrap(),
    );
    assert_eq!(again.fence.epoch, 1);
    assert!(again.renewed);
    assert!(!again.allows_exclusive_startup());
    assert_eq!(
        repo.read(NAME).unwrap().unwrap().heartbeat_at,
        lease_timestamp(t0() + Duration::seconds(5))
    );
}

#[test]
fn heartbeat_keeps_the_lease_live_past_the_ttl() {
    let repo = repo();
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    assert!(repo
        .heartbeat(NAME, &a.fence, &|| t0() + Duration::seconds(20))
        .unwrap());
    // 40 s after acquire, 20 s after the heartbeat: still live.
    held(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(40))
            .unwrap(),
    );
}

#[test]
fn expired_lease_is_taken_over_and_fences_the_old_holder() {
    let repo = repo();
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    let b = grant(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(30))
            .unwrap(),
    );
    assert_eq!(b.fence.epoch, 2);
    assert!(b.took_over_expired);
    assert!(!b.previous_released_clean);
    assert!(!b.allows_exclusive_startup(), "expired takeover is Shared");

    let later = t0() + Duration::seconds(31);
    assert!(!repo.heartbeat(NAME, &a.fence, &|| later).unwrap());
    assert!(!repo.release(NAME, &a.fence, &|| later).unwrap());
    assert!(!repo.holds(&a.fence).unwrap());
    assert!(repo.holds(&b.fence).unwrap());
    let row = repo.read(NAME).unwrap().unwrap();
    assert_eq!(row.owner_id.as_deref(), Some("b"));
    assert_eq!(row.epoch, 2);
}

#[test]
fn clean_release_frees_the_lease_and_allows_exclusive_startup() {
    let repo = repo();
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    assert!(repo
        .release(NAME, &a.fence, &|| t0() + Duration::seconds(1))
        .unwrap());
    let row = repo.read(NAME).unwrap().unwrap();
    assert_eq!(row.owner_id, None);
    assert_eq!(row.owner_kind, None);
    assert_eq!(row.pid, None);
    assert!(row.released_clean);
    assert_eq!(row.epoch, 1, "release keeps the epoch");
    assert!(!repo.holds(&a.fence).unwrap());

    // Released, so free at once (no TTL wait), and the handover was clean.
    let b = grant(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(2))
            .unwrap(),
    );
    assert_eq!(b.fence.epoch, 2);
    assert!(!b.took_over_expired);
    assert!(b.allows_exclusive_startup());
    // The same owner coming back after its own release gets a new epoch too.
    assert!(repo
        .release(NAME, &b.fence, &|| t0() + Duration::seconds(3))
        .unwrap());
    let b2 = grant(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(4))
            .unwrap(),
    );
    assert_eq!(b2.fence.epoch, 3);
    assert!(!b2.renewed);
}

#[test]
fn epoch_never_goes_back_across_takeovers_and_releases() {
    let repo = repo();
    let mut now = t0();
    let mut last = 0;
    for round in 0..12 {
        let id = format!("owner-{}", round % 3);
        let g = grant(repo.try_acquire(NAME, &owner(&id), &|| now).unwrap());
        assert_eq!(g.fence.epoch, last + 1, "round {round}");
        last = g.fence.epoch;
        if round % 2 == 0 {
            repo.release(NAME, &g.fence, &|| now).unwrap();
            now += Duration::seconds(1);
        } else {
            now += Duration::seconds(31);
        }
    }
}

/// Clock jumps, as seen by contenders and by the holder.
#[test]
fn clock_jumps_are_bounded() {
    let repo = repo();
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());

    // Clock went back 50 s: the heartbeat looks 50 s ahead, within skew; still live.
    held(
        repo.try_acquire(NAME, &owner("b"), &|| t0() - Duration::seconds(50))
            .unwrap(),
    );
    // The holder itself renews regardless of how its clock moved.
    assert!(repo
        .heartbeat(NAME, &a.fence, &|| t0() - Duration::seconds(50))
        .unwrap());
    assert_eq!(
        repo.read(NAME).unwrap().unwrap().heartbeat_at,
        lease_timestamp(t0() - Duration::seconds(50))
    );

    // A heartbeat written by a clock far ahead (2099) does not pin the lease.
    let far = DateTime::parse_from_rfc3339("2099-01-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    assert!(repo.heartbeat(NAME, &a.fence, &|| far).unwrap());
    let b = grant(repo.try_acquire(NAME, &owner("b"), &t0).unwrap());
    assert!(b.took_over_expired);
    assert_eq!(b.fence.epoch, 2);

    // Clock jumped forward past the TTL: a contender may take over; the old holder's
    // writes are fenced off from then on.
    let c = grant(
        repo.try_acquire(NAME, &owner("c"), &|| t0() + Duration::minutes(5))
            .unwrap(),
    );
    assert_eq!(c.fence.epoch, 3);
    assert!(!repo.heartbeat(NAME, &b.fence, &t0).unwrap());
}

#[test]
fn unparsable_heartbeat_counts_as_expired() {
    let repo = repo();
    grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    repo.db
        .connection()
        .unwrap()
        .execute(
            "UPDATE orchestration_leases SET heartbeat_at = 'garbage' WHERE name = ?1",
            [NAME],
        )
        .unwrap();
    let b = grant(repo.try_acquire(NAME, &owner("b"), &t0).unwrap());
    assert!(b.took_over_expired);
}

/// Only migration V53 seeds the row. A row that vanished at runtime is an error:
/// recreating it would restart the epoch at 0, so the next holder would get
/// epoch 1 again and an old (owner, 1) fence would come back to life.
#[test]
fn a_deleted_row_fails_closed_instead_of_restarting_the_epoch() {
    let repo = repo();
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    assert_eq!(a.fence.epoch, 1);
    repo.db
        .connection()
        .unwrap()
        .execute("DELETE FROM orchestration_leases", [])
        .unwrap();
    let later = || t0() + Duration::seconds(1);
    assert!(repo.try_acquire(NAME, &owner("a"), &later).is_err());
    assert!(repo.try_acquire(NAME, &owner("b"), &later).is_err());
    assert_eq!(repo.read(NAME).unwrap(), None, "nothing was recreated");
    assert!(!repo.heartbeat(NAME, &a.fence, &later).unwrap());
    assert!(!repo.holds(&a.fence).unwrap(), "the old fence stays dead");
}

/// The fence clause, ANDed into an ordinary UPDATE, lets the write through only
/// while the writer still holds the epoch.
#[test]
fn fence_clause_gates_other_writes() {
    let repo = repo();
    let conn_db = repo.db.clone();
    conn_db
        .connection()
        .unwrap()
        .execute_batch(
            "CREATE TABLE fenced (id INTEGER PRIMARY KEY, v INTEGER);
                        INSERT INTO fenced VALUES (1, 0);",
        )
        .unwrap();
    let write = |fence: &LeaseFence, value: i64| -> usize {
        let sql = format!(
            "UPDATE fenced SET v = ?1 WHERE id = 1 AND {}",
            lease_fence_clause(2, 3)
        );
        conn_db
            .connection()
            .unwrap()
            .execute(&sql, params![value, fence.epoch, fence.owner_id])
            .unwrap()
    };
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    assert_eq!(write(&a.fence, 1), 1);
    let forged = LeaseFence {
        epoch: a.fence.epoch,
        owner_id: "b".into(),
    };
    assert_eq!(write(&forged, 9), 0, "owner must match");
    let b = grant(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(30))
            .unwrap(),
    );
    assert_eq!(write(&a.fence, 2), 0, "old epoch is fenced off");
    assert_eq!(write(&b.fence, 3), 1);
    repo.release(NAME, &b.fence, &|| t0() + Duration::seconds(31))
        .unwrap();
    assert_eq!(write(&b.fence, 4), 0, "released lease fences too");
    // Same owner back with a new epoch: its old epoch stays fenced off.
    let b2 = grant(
        repo.try_acquire(NAME, &owner("b"), &|| t0() + Duration::seconds(32))
            .unwrap(),
    );
    assert_eq!(b2.fence.epoch, b.fence.epoch + 1);
    assert_eq!(write(&b.fence, 5), 0, "same owner, stale epoch");
    assert!(!repo
        .heartbeat(NAME, &b.fence, &|| t0() + Duration::seconds(33))
        .unwrap());
    assert!(!repo
        .release(NAME, &b.fence, &|| t0() + Duration::seconds(33))
        .unwrap());
    assert!(!repo.holds(&b.fence).unwrap());
    assert_eq!(write(&b2.fence, 3), 1);
    let v: i64 = conn_db
        .connection()
        .unwrap()
        .query_row("SELECT v FROM fenced WHERE id = 1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(v, 3);
}

/// A takeover whose read went stale loses the CAS instead of overwriting.
#[test]
fn takeover_compares_the_row_it_read() {
    let repo = repo();
    grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    let stale = repo.read(NAME).unwrap().unwrap();
    let conn = repo.db.connection().unwrap();
    // Holder heartbeats between the contender's read and its write.
    conn.execute(
        "UPDATE orchestration_leases SET heartbeat_at = ?1",
        [lease_timestamp(t0() + Duration::seconds(29))],
    )
    .unwrap();
    let now = lease_timestamp(t0() + Duration::seconds(31));
    assert_eq!(take(&*conn, NAME, &owner("b"), &stale, &now).unwrap(), None);
    drop(conn);
    assert_eq!(
        repo.read(NAME).unwrap().unwrap().owner_id.as_deref(),
        Some("a")
    );
}

/// V53 on a file DB: a V52 database gains the seeded table, and replaying V53
/// over an existing table keeps the live row (CREATE IF NOT EXISTS + INSERT OR IGNORE).
#[test]
fn v53_upgrades_a_v52_database_and_replays_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    let max_version = |db: &Database| -> i64 {
        db.connection()
            .unwrap()
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    let latest = {
        let db = Database::new(path.clone()).unwrap();
        let latest = max_version(&db);
        assert!(latest >= 53);
        db.connection()
            .unwrap()
            .execute_batch(
                "DROP TABLE orchestration_leases;
                 DELETE FROM schema_migrations WHERE version >= 53;",
            )
            .unwrap();
        latest
    };
    let db = Arc::new(Database::new(path.clone()).unwrap());
    assert_eq!(max_version(&db), latest);
    let repo = LeaseRepository::new(db.clone());
    let row = repo.read(NAME).unwrap().unwrap();
    assert_eq!(
        (row.owner_id, row.epoch, row.released_clean),
        (None, 0, true)
    );

    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    let held_row = repo.read(NAME).unwrap().unwrap();
    db.connection()
        .unwrap()
        .execute("DELETE FROM schema_migrations WHERE version >= 53", [])
        .unwrap();
    drop(repo);
    drop(db);

    let db = Arc::new(Database::new(path).unwrap());
    assert_eq!(max_version(&db), latest);
    let repo = LeaseRepository::new(db);
    assert_eq!(repo.read(NAME).unwrap().unwrap(), held_row);
    assert!(repo.holds(&a.fence).unwrap());
}

/// The takeover CAS also compares the epoch: a lease that was taken and released
/// again with the very same heartbeat timestamp (owner NULL, same heartbeat_at)
/// still defeats a contender whose read predates it.
#[test]
fn takeover_compares_the_epoch_it_read() {
    let repo = repo();
    let stale = repo.read(NAME).unwrap().unwrap();
    let conn = repo.db.connection().unwrap();
    conn.execute("UPDATE orchestration_leases SET epoch = epoch + 2", [])
        .unwrap();
    let now = lease_timestamp(t0());
    assert_eq!(take(&*conn, NAME, &owner("b"), &stale, &now).unwrap(), None);
    drop(conn);
    assert_eq!(repo.read(NAME).unwrap().unwrap().owner_id, None);
}

fn file_repos(dir: &tempfile::TempDir) -> (LeaseRepository, LeaseRepository) {
    let path = dir.path().join("data.db");
    let open = || LeaseRepository::new(Arc::new(Database::new(path.clone()).unwrap()));
    (open(), open())
}

/// Codex must-fix 1: contender B reads the clock at t=1, stalls until t=70, and
/// in the meantime holder A heartbeats at t=70. B must judge A's heartbeat
/// against a clock sampled no earlier than its read of the row; otherwise A's
/// fresh heartbeat looks 69 s in the future (beyond the 60 s skew), is treated as
/// expired, and a healthy lease is stolen. The clock hook runs A's heartbeat on
/// a second connection to the same file at the moment B samples time.
#[test]
fn a_delayed_contender_cannot_steal_a_freshly_renewed_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (repo_a, repo_b) = file_repos(&dir);
    let a = grant(repo_a.try_acquire(NAME, &owner("a"), &t0).unwrap());

    let stalled = std::cell::Cell::new(false);
    let delayed_clock = || {
        if !stalled.replace(true) {
            // B reads t=1, then stalls; while it waits, A renews at t=70.
            let renewed = repo_a
                .heartbeat(NAME, &a.fence, &|| t0() + Duration::seconds(70))
                .unwrap();
            assert!(renewed);
            t0() + Duration::seconds(1)
        } else {
            t0() + Duration::seconds(70)
        }
    };
    let outcome = repo_b
        .try_acquire(NAME, &owner("b"), &delayed_clock)
        .unwrap();
    assert!(
        matches!(outcome, AcquireOutcome::HeldByOther(_)),
        "stole a live lease: {outcome:?}"
    );
    assert!(repo_a.holds(&a.fence).unwrap());
}

/// The clock is sampled again on every CAS retry. B's first attempt sees A's
/// heartbeat at t=0 as expired at t=40, but A renews at t=105 before B's CAS
/// lands, so the CAS misses. On the retry B re-reads the row; if it kept judging
/// with t=40, A's t=105 heartbeat would look 65 s ahead, distrusted, and stolen.
#[test]
fn every_acquire_retry_samples_the_clock_again() {
    let dir = tempfile::tempdir().unwrap();
    let (repo_a, repo_b) = file_repos(&dir);
    let a = grant(repo_a.try_acquire(NAME, &owner("a"), &t0).unwrap());

    let calls = std::cell::Cell::new(0);
    let clock = || {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            assert!(repo_a
                .heartbeat(NAME, &a.fence, &|| t0() + Duration::seconds(105))
                .unwrap());
            t0() + Duration::seconds(40)
        } else {
            t0() + Duration::seconds(105)
        }
    };
    let outcome = repo_b.try_acquire(NAME, &owner("b"), &clock).unwrap();
    assert!(
        matches!(outcome, AcquireOutcome::HeldByOther(_)),
        "stole a live lease on retry: {outcome:?}"
    );
    assert!(calls.get() >= 2, "the retry sampled the clock again");
    assert!(repo_a.holds(&a.fence).unwrap());
}

/// S1's desktop exit: free the row at once, but do not claim a drain. The next
/// holder gets it without a TTL wait and is told the handover was not clean.
#[test]
fn unclean_release_frees_the_lease_without_claiming_a_drain() {
    let repo = repo();
    let a = grant(repo.try_acquire(NAME, &owner("a"), &t0).unwrap());
    let later = || t0() + Duration::seconds(1);
    assert!(repo.release_unclean(NAME, &a.fence, &later).unwrap());
    let row = repo.read(NAME).unwrap().unwrap();
    assert_eq!(
        (row.owner_id, row.epoch, row.released_clean),
        (None, 1, false)
    );
    assert!(!repo.holds(&a.fence).unwrap());
    assert!(!repo.release_unclean(NAME, &a.fence, &later).unwrap());

    let b = grant(repo.try_acquire(NAME, &owner("b"), &later).unwrap());
    assert_eq!(b.fence.epoch, 2);
    assert!(!b.took_over_expired, "free at once, no TTL wait");
    assert!(!b.previous_released_clean);
    assert!(!b.allows_exclusive_startup());
}

// --- follower (route B S8a): the daemon's lease writes go through follower_write_tx ---

fn follower_repo(dir: &tempfile::TempDir) -> (LeaseRepository, LeaseRepository) {
    let path = dir.path().join("data.db");
    let desktop = LeaseRepository::new(Arc::new(Database::new(path.clone()).unwrap()));
    let follower = Database::open_follower(&path, crate::repository::daemon_follower_window())
        .unwrap()
        .database;
    (desktop, LeaseRepository::new(Arc::new(follower)))
}

fn bump_schema_past_the_window(path: &std::path::Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute(
        "INSERT INTO schema_migrations (version, description) VALUES (?1, 'test')",
        params![crate::repository::LATEST_SCHEMA_VERSION + 1],
    )
    .unwrap();
}

#[test]
fn a_follower_acquires_heartbeats_and_releases_like_the_desktop() {
    let dir = tempfile::tempdir().unwrap();
    let (desktop, follower) = follower_repo(&dir);
    let daemon = LeaseOwner {
        kind: LeaseOwnerKind::Daemon,
        ..owner("daemon")
    };
    let g = grant(follower.try_acquire(NAME, &daemon, &t0).unwrap());
    assert_eq!(g.fence.epoch, 1);
    assert!(g.allows_exclusive_startup());
    // The desktop sees the daemon's row and is refused.
    let row = held(desktop.try_acquire(NAME, &owner("desk"), &t0).unwrap());
    assert_eq!(row.owner_kind.as_deref(), Some("daemon"));
    assert!(follower.holds(&g.fence).unwrap());
    assert!(follower.heartbeat(NAME, &g.fence, &t0).unwrap());
    assert!(follower.release(NAME, &g.fence, &t0).unwrap());
    let row = follower.read(NAME).unwrap().unwrap();
    assert!(row.owner_id.is_none() && row.released_clean);
    // A second release is a no-op, not an error.
    assert!(!follower.release(NAME, &g.fence, &t0).unwrap());
    let next = grant(desktop.try_acquire(NAME, &owner("desk"), &t0).unwrap());
    assert_eq!(next.fence.epoch, 2);
    assert!(!follower.holds(&g.fence).unwrap());
}

#[test]
fn a_follower_never_writes_the_lease_outside_its_window() {
    let dir = tempfile::tempdir().unwrap();
    let (desktop, follower) = follower_repo(&dir);
    let daemon = LeaseOwner {
        kind: LeaseOwnerKind::Daemon,
        ..owner("daemon")
    };
    let g = grant(follower.try_acquire(NAME, &daemon, &t0).unwrap());
    bump_schema_past_the_window(&dir.path().join("data.db"));
    assert!(follower.heartbeat(NAME, &g.fence, &t0).is_err());
    assert!(follower.release(NAME, &g.fence, &t0).is_err());
    assert!(follower.try_acquire(NAME, &daemon, &t0).is_err());
    // Reads still work, and the row is exactly what the follower last wrote.
    let row = desktop.read(NAME).unwrap().unwrap();
    assert_eq!(row.owner_id.as_deref(), Some("daemon"));
    assert_eq!(row.epoch, 1);
    assert!(follower.holds(&g.fence).unwrap());
}
