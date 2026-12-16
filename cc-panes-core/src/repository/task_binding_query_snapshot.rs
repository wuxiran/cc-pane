//! Cheap page snapshot identity without scanning/hashing the task table.
//!
//! SQLite's total_changes covers writes through this connection; data_version
//! covers commits from other connections. The repository epoch prevents comparing
//! connection-local counters across a restart. Both counters are sampled while
//! the same read transaction owns the page's count and rows.
//!
//! The read transaction is [`Database::read_snapshot`]: a deferred transaction on
//! the desktop connection, `follower_read_snapshot` on a follower (docs/123 §8.4a).
//! A follower replaces its connection on refresh (read-only <-> read-write), and
//! the new connection's counters start over; follower revisions therefore also
//! carry the connection generation, sampled under the same connection lock
//! (Codex S8b-R round 1 #5). Desktop revisions are unchanged.
use super::{Database, DbRead};

fn version(snapshot: &DbRead<'_>) -> Result<(u64, i64), String> {
    // This pragma establishes/reads the main database snapshot. Unsupported
    // engines fail the request rather than returning an unversioned mixed page.
    let external: i64 = snapshot
        .data_version()
        .map_err(|error| format!("Unable to read task page revision: {error}"))?;
    Ok((snapshot.total_changes(), external))
}

pub(super) fn read<T>(
    db: &Database,
    epoch: &str,
    read_page: impl FnOnce(&DbRead<'_>) -> Result<T, String>,
) -> Result<(T, String), String> {
    db.read_snapshot(|snapshot| page_with_revision(snapshot, epoch, read_page))
}

/// The page and its revision, both taken inside the caller's read transaction.
fn page_with_revision<T>(
    snapshot: &DbRead<'_>,
    epoch: &str,
    read_page: impl FnOnce(&DbRead<'_>) -> Result<T, String>,
) -> Result<(T, String), String> {
    let before = version(snapshot)?;
    let page = read_page(snapshot)?;
    let after = version(snapshot)?;
    if before != after {
        return Err("[TASK_QUERY_SNAPSHOT_CHANGED] Task page snapshot changed during the read; retry the query".into());
    }
    // Rollbacks and writes to unrelated tables can conservatively invalidate a
    // revision. Clients must treat it as opaque, not as a count or task version.
    let revision = match snapshot.connection_generation() {
        None => format!("task-page-v1:{epoch}:{}:{}", before.0, before.1),
        Some(generation) => format!(
            "task-page-v1:{epoch}:g{generation}:{}:{}",
            before.0, before.1
        ),
    };
    Ok((page, revision))
}

#[cfg(test)]
#[path = "task_binding_query_snapshot_tests.rs"]
mod tests;
