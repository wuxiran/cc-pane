//! Persistence for the orchestration host lease (docs/123 §5.2, V53).
//!
//! Every write is a compare-and-set on the row as last read, so two processes on
//! the same database file can race freely: SQLite serialises the UPDATEs and the
//! loser matches 0 rows. Acquire reads the row first (it needs the old
//! `released_clean`, which `UPDATE … RETURNING` cannot give back) and then updates
//! only if `epoch`, `owner_id` and `heartbeat_at` are still what it read.
//!
//! Callers pass a clock, and the repository samples it only once it holds the
//! connection and has read the row it is about to judge, again on every CAS
//! retry. A `now` sampled earlier could be older than a heartbeat written while
//! the caller waited; that heartbeat would then look far in the future and be
//! wrongly distrusted as expired (codex review of S1, must-fix 1).
//!
//! The lease row is seeded by migration V53 only. A missing row at runtime is an
//! error: recreating it would restart the epoch at 0 and revive old fences.
//!
//! On a follower database (the daemon, docs/123 §5.4 / S8) there is no raw
//! connection: every write goes through [`Database::follower_write_tx`] (one
//! `BEGIN IMMEDIATE` transaction that re-checks the schema window first, so a lease
//! is never taken, renewed or released on a database outside the daemon's window)
//! and every read through [`Database::follower_read`]. The SQL is the same on both
//! paths; [`LeaseSql`] is the small surface they share.

use super::{Database, FollowerReader, FollowerTx};
use crate::models::orchestration_lease::*;
use crate::utils::error::{AppError, AppResult};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Params, Row};
use std::sync::Arc;

/// The statement shapes the lease needs, over a desktop connection or a follower handle.
trait LeaseSql {
    fn exec<P: Params>(&self, sql: &str, params: P) -> AppResult<usize>;
    fn row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> AppResult<Option<T>>;
}

impl LeaseSql for Connection {
    fn exec<P: Params>(&self, sql: &str, params: P) -> AppResult<usize> {
        Ok(self.execute(sql, params)?)
    }

    fn row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> AppResult<Option<T>> {
        Ok(self.query_row(sql, params, map).optional()?)
    }
}

impl LeaseSql for FollowerTx<'_> {
    fn exec<P: Params>(&self, sql: &str, params: P) -> AppResult<usize> {
        self.execute(sql, params)
    }

    fn row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> AppResult<Option<T>> {
        self.query_row_optional(sql, params, map)
    }
}

impl LeaseSql for FollowerReader<'_> {
    fn exec<P: Params>(&self, _sql: &str, _params: P) -> AppResult<usize> {
        Err(AppError::from(
            "orchestration lease writes need a follower write transaction",
        ))
    }

    fn row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> AppResult<Option<T>> {
        self.query_row_optional(sql, params, map)
    }
}

/// Run `$body` with `$sql` bound to a writable [`LeaseSql`]: the desktop connection,
/// or a follower write transaction (window re-checked inside it).
macro_rules! with_writer {
    ($repo:expr, |$sql:ident| $body:expr) => {
        if $repo.is_follower() {
            Ok($repo.db.follower_write_tx(|$sql| $body)?)
        } else {
            let guard = $repo.db.connection()?;
            let $sql: &Connection = &guard;
            $body
        }
    };
}

/// Same for reads: the desktop connection, or a follower read handle.
macro_rules! with_reader {
    ($repo:expr, |$sql:ident| $body:expr) => {
        if $repo.is_follower() {
            Ok($repo.db.follower_read(|$sql| $body)?)
        } else {
            let guard = $repo.db.connection()?;
            let $sql: &Connection = &guard;
            $body
        }
    };
}

/// Attempts before acquire gives up on a row that keeps changing under it.
const ACQUIRE_ATTEMPTS: usize = 4;

/// Wall clock handed to the repository; sampled as late as possible.
pub type LeaseNow<'a> = &'a dyn Fn() -> DateTime<Utc>;

fn missing_row(name: &str) -> AppError {
    AppError::from(format!(
        "orchestration lease row '{name}' is missing (V53 seeds it; refusing to recreate \
         it because that would restart the fencing epoch)"
    ))
}

#[derive(Clone)]
pub struct LeaseRepository {
    db: Arc<Database>,
}

fn read_row(conn: &impl LeaseSql, name: &str) -> AppResult<Option<LeaseRow>> {
    conn.row(
        "SELECT name, owner_id, owner_kind, pid, started_at, heartbeat_at, epoch,
                    protocol, released_clean
             FROM orchestration_leases WHERE name = ?1",
        [name],
        |row| {
            Ok(LeaseRow {
                name: row.get(0)?,
                owner_id: row.get(1)?,
                owner_kind: row.get(2)?,
                pid: row.get(3)?,
                started_at: row.get(4)?,
                heartbeat_at: row.get(5)?,
                epoch: row.get(6)?,
                protocol: row.get(7)?,
                released_clean: row.get::<_, i64>(8)? != 0,
            })
        },
    )
}

impl LeaseRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    fn is_follower(&self) -> bool {
        self.db.follower_status().is_some()
    }

    /// The row, or `None` if it is missing.
    pub fn read(&self, name: &str) -> AppResult<Option<LeaseRow>> {
        with_reader!(self, |sql| read_row(sql, name))
    }

    /// Take the lease if it is free or expired, or renew it if `owner` already holds it.
    pub fn try_acquire(
        &self,
        name: &str,
        owner: &LeaseOwner,
        clock: LeaseNow<'_>,
    ) -> AppResult<AcquireOutcome> {
        with_writer!(self, |sql| acquire_on(sql, name, owner, clock))
    }

    /// Renew the heartbeat. `false` = the lease is no longer ours (taken over or released).
    pub fn heartbeat(
        &self,
        name: &str,
        fence: &LeaseFence,
        clock: LeaseNow<'_>,
    ) -> AppResult<bool> {
        with_writer!(self, |sql| {
            let changed = sql.exec(
                "UPDATE orchestration_leases SET heartbeat_at = ?2
                 WHERE name = ?1 AND epoch = ?3 AND owner_id = ?4",
                params![name, lease_timestamp(clock()), fence.epoch, fence.owner_id],
            )?;
            Ok(changed == 1)
        })
    }

    /// Give the lease up after draining (marks `released_clean`). `false` = it was
    /// not ours any more, nothing changed.
    pub fn release(&self, name: &str, fence: &LeaseFence, clock: LeaseNow<'_>) -> AppResult<bool> {
        self.release_as(name, fence, clock, true)
    }

    /// Give the lease up **without** claiming a drain: the row becomes free at once
    /// (no TTL wait for the next holder) but `released_clean` stays 0, so the next
    /// holder must not start in `ExclusiveStartup`. S1's desktop exit path uses this:
    /// aborting the driver is not a drain (docs/123 §8.2).
    pub fn release_unclean(
        &self,
        name: &str,
        fence: &LeaseFence,
        clock: LeaseNow<'_>,
    ) -> AppResult<bool> {
        self.release_as(name, fence, clock, false)
    }

    fn release_as(
        &self,
        name: &str,
        fence: &LeaseFence,
        clock: LeaseNow<'_>,
        clean: bool,
    ) -> AppResult<bool> {
        with_writer!(self, |sql| {
            let now = clock();
            let changed = sql.exec(
                "UPDATE orchestration_leases
                 SET owner_id = NULL, owner_kind = NULL, pid = NULL, started_at = NULL,
                     heartbeat_at = ?2, released_clean = ?5
                 WHERE name = ?1 AND epoch = ?3 AND owner_id = ?4",
                params![
                    name,
                    lease_timestamp(now),
                    fence.epoch,
                    fence.owner_id,
                    i64::from(clean)
                ],
            )?;
            Ok(changed == 1)
        })
    }

    /// Whether `fence` still owns the lease, using the same clause other SQL ANDs in.
    pub fn holds(&self, fence: &LeaseFence) -> AppResult<bool> {
        let query = format!("SELECT {}", lease_fence_clause(1, 2));
        with_reader!(self, |sql| {
            Ok(sql
                .row(&query, params![fence.epoch, fence.owner_id], |row| {
                    row.get::<_, bool>(0)
                })?
                .unwrap_or(false))
        })
    }
}

/// Acquire (or renew) inside one connection / follower transaction.
fn acquire_on(
    conn: &impl LeaseSql,
    name: &str,
    owner: &LeaseOwner,
    clock: LeaseNow<'_>,
) -> AppResult<AcquireOutcome> {
    for _ in 0..ACQUIRE_ATTEMPTS {
        let row = read_row(conn, name)?.ok_or_else(|| missing_row(name))?;
        // Sampled after the read, per attempt: never older than the row it judges.
        let now = clock();
        let now_text = lease_timestamp(now);
        if row.owner_id.as_deref() == Some(owner.id.as_str()) {
            if renew(conn, name, owner, &row, &now_text)? {
                return Ok(AcquireOutcome::Acquired(LeaseGrant {
                    fence: LeaseFence {
                        epoch: row.epoch,
                        owner_id: owner.id.clone(),
                    },
                    renewed: true,
                    took_over_expired: false,
                    previous_released_clean: row.released_clean,
                }));
            }
            continue;
        }
        let vacancy = lease_vacancy(&row, now);
        if vacancy == LeaseVacancy::Live {
            return Ok(AcquireOutcome::HeldByOther(row));
        }
        if let Some(epoch) = take(conn, name, owner, &row, &now_text)? {
            return Ok(AcquireOutcome::Acquired(LeaseGrant {
                fence: LeaseFence {
                    epoch,
                    owner_id: owner.id.clone(),
                },
                renewed: false,
                took_over_expired: vacancy == LeaseVacancy::Expired,
                previous_released_clean: row.released_clean,
            }));
        }
    }
    match read_row(conn, name)? {
        Some(row) => Ok(AcquireOutcome::HeldByOther(row)),
        None => Err(missing_row(name)),
    }
}

/// Same holder asks again: refresh heartbeat and identity, keep the epoch.
fn renew(
    conn: &impl LeaseSql,
    name: &str,
    owner: &LeaseOwner,
    row: &LeaseRow,
    now: &str,
) -> AppResult<bool> {
    let changed = conn.exec(
        "UPDATE orchestration_leases
         SET heartbeat_at = ?2, owner_kind = ?3, pid = ?4, protocol = ?5
         WHERE name = ?1 AND owner_id = ?6 AND epoch = ?7",
        params![
            name,
            now,
            owner.kind.as_str(),
            owner.pid,
            owner.protocol,
            owner.id,
            row.epoch
        ],
    )?;
    Ok(changed == 1)
}

/// Change of holder: CAS on the row as read, epoch + 1. `None` = lost the race.
fn take(
    conn: &impl LeaseSql,
    name: &str,
    owner: &LeaseOwner,
    row: &LeaseRow,
    now: &str,
) -> AppResult<Option<i64>> {
    conn.row(
        "UPDATE orchestration_leases
             SET owner_id = ?2, owner_kind = ?3, pid = ?4, started_at = ?5, protocol = ?6,
                 heartbeat_at = ?7, epoch = epoch + 1, released_clean = 0
             WHERE name = ?1 AND epoch = ?8 AND owner_id IS ?9 AND heartbeat_at = ?10
             RETURNING epoch",
        params![
            name,
            owner.id,
            owner.kind.as_str(),
            owner.pid,
            owner.started_at,
            owner.protocol,
            now,
            row.epoch,
            row.owner_id,
            row.heartbeat_at
        ],
        |result| result.get::<_, i64>(0),
    )
}

#[cfg(test)]
#[path = "orchestration_lease_repo_tests.rs"]
mod tests;
