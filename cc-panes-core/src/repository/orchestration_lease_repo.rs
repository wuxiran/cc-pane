//! Persistence for the orchestration host lease (docs/123 §5.2, V53).
//!
//! Every write is a compare-and-set on the row as last read, so two processes on
//! the same database file can race freely: SQLite serialises the UPDATEs and the
//! loser matches 0 rows. Acquire reads the row first (it needs the old
//! `released_clean`, which `UPDATE … RETURNING` cannot give back) and then updates
//! only if `epoch`, `owner_id` and `heartbeat_at` are still what it read.
//!
//! Callers pass `now`; the repository never reads the clock.

use super::Database;
use crate::models::orchestration_lease::*;
use crate::utils::error::{AppError, AppResult};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Arc;

/// Attempts before acquire gives up on a row that keeps changing under it.
const ACQUIRE_ATTEMPTS: usize = 4;

#[derive(Clone)]
pub struct LeaseRepository {
    db: Arc<Database>,
}

fn read_row(conn: &Connection, name: &str) -> AppResult<Option<LeaseRow>> {
    Ok(conn
        .query_row(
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
        .optional()?)
}

impl LeaseRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    /// The row, or `None` if it was never seeded.
    pub fn read(&self, name: &str) -> AppResult<Option<LeaseRow>> {
        let conn = self.db.connection()?;
        read_row(&conn, name)
    }

    /// Take the lease if it is free or expired, or renew it if `owner` already holds it.
    pub fn try_acquire(
        &self,
        name: &str,
        owner: &LeaseOwner,
        now: DateTime<Utc>,
    ) -> AppResult<AcquireOutcome> {
        let conn = self.db.connection()?;
        let now_text = lease_timestamp(now);
        for _ in 0..ACQUIRE_ATTEMPTS {
            let row = match read_row(&conn, name)? {
                Some(row) => row,
                None => {
                    // V53 seeds the row; recreate it if someone deleted it.
                    conn.execute(
                        "INSERT OR IGNORE INTO orchestration_leases
                            (name, heartbeat_at, released_clean) VALUES (?1, ?2, 1)",
                        params![name, lease_timestamp(DateTime::<Utc>::UNIX_EPOCH)],
                    )?;
                    continue;
                }
            };
            if row.owner_id.as_deref() == Some(owner.id.as_str()) {
                if renew(&conn, name, owner, &row, &now_text)? {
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
            if let Some(epoch) = take(&conn, name, owner, &row, &now_text)? {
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
        match read_row(&conn, name)? {
            Some(row) => Ok(AcquireOutcome::HeldByOther(row)),
            None => Err(AppError::from("orchestration lease row is missing")),
        }
    }

    /// Renew the heartbeat. `false` = the lease is no longer ours (taken over or released).
    pub fn heartbeat(&self, name: &str, fence: &LeaseFence, now: DateTime<Utc>) -> AppResult<bool> {
        let conn = self.db.connection()?;
        let changed = conn.execute(
            "UPDATE orchestration_leases SET heartbeat_at = ?2
             WHERE name = ?1 AND epoch = ?3 AND owner_id = ?4",
            params![name, lease_timestamp(now), fence.epoch, fence.owner_id],
        )?;
        Ok(changed == 1)
    }

    /// Give the lease up after draining (marks `released_clean`). `false` = it was
    /// not ours any more, nothing changed.
    pub fn release(&self, name: &str, fence: &LeaseFence, now: DateTime<Utc>) -> AppResult<bool> {
        let conn = self.db.connection()?;
        let changed = conn.execute(
            "UPDATE orchestration_leases
             SET owner_id = NULL, owner_kind = NULL, pid = NULL, started_at = NULL,
                 heartbeat_at = ?2, released_clean = 1
             WHERE name = ?1 AND epoch = ?3 AND owner_id = ?4",
            params![name, lease_timestamp(now), fence.epoch, fence.owner_id],
        )?;
        Ok(changed == 1)
    }

    /// Whether `fence` still owns the lease, using the same clause other SQL ANDs in.
    pub fn holds(&self, fence: &LeaseFence) -> AppResult<bool> {
        let conn = self.db.connection()?;
        let sql = format!("SELECT {}", lease_fence_clause(1, 2));
        Ok(
            conn.query_row(&sql, params![fence.epoch, fence.owner_id], |row| {
                row.get::<_, bool>(0)
            })?,
        )
    }
}

/// Same holder asks again: refresh heartbeat and identity, keep the epoch.
fn renew(
    conn: &Connection,
    name: &str,
    owner: &LeaseOwner,
    row: &LeaseRow,
    now: &str,
) -> AppResult<bool> {
    let changed = conn.execute(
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
    conn: &Connection,
    name: &str,
    owner: &LeaseOwner,
    row: &LeaseRow,
    now: &str,
) -> AppResult<Option<i64>> {
    Ok(conn
        .query_row(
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
        .optional()?)
}

#[cfg(test)]
#[path = "orchestration_lease_repo_tests.rs"]
mod tests;
