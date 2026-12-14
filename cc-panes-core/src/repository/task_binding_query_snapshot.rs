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
mod tests {
    use super::*;
    use rusqlite::{Connection, TransactionBehavior};

    /// A migrated data.db with an extra `sample` table, plus its path.
    fn database(seed: &str) -> (tempfile::TempDir, Database, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("data.db");
        let db = Database::new(path.clone()).unwrap();
        db.connection().unwrap().execute_batch(seed).unwrap();
        (directory, db, path)
    }

    #[test]
    fn external_commit_between_count_and_rows_keeps_one_snapshot_and_changes_the_next() {
        let (_dir, reader, path) = database(
            "CREATE TABLE sample(id TEXT PRIMARY KEY, value TEXT); INSERT INTO sample VALUES('old','before');",
        );
        let writer = Connection::open(&path).unwrap();
        let ((count, rows), revision) = read(&reader, "epoch", |transaction| {
            let count: u32 = transaction.query_row("SELECT count(*) FROM sample", [], |row| row.get(0)).unwrap();
            writer.execute_batch("BEGIN; DELETE FROM sample; INSERT INTO sample VALUES('new','after'); INSERT INTO sample VALUES('extra','after'); COMMIT;").unwrap();
            let mut statement = transaction.prepare("SELECT id FROM sample ORDER BY id").unwrap();
            let rows = statement.query_map([], |row| row.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
            Ok((count, rows))
        }).unwrap();
        assert_eq!(count, 1);
        assert_eq!(rows, ["old"]);
        let (new_count, new_revision) = read(&reader, "epoch", |transaction| {
            transaction
                .query_row("SELECT count(*) FROM sample", [], |row| {
                    row.get::<_, u32>(0)
                })
                .map_err(|error| error.to_string())
        })
        .unwrap();
        assert_eq!(new_count, 2);
        assert_ne!(revision, new_revision);
    }

    #[test]
    fn external_rollback_leaves_committed_revision_unchanged() {
        let (_dir, reader, path) =
            database("CREATE TABLE sample(id INTEGER); INSERT INTO sample VALUES(1);");
        let writer = Connection::open(&path).unwrap();
        let (_, before) = read(&reader, "epoch", |_| Ok(())).unwrap();
        writer
            .execute_batch("BEGIN; UPDATE sample SET id=2; ROLLBACK;")
            .unwrap();
        let (value, after) = read(&reader, "epoch", |transaction| {
            transaction
                .query_row("SELECT id FROM sample", [], |row| row.get::<_, i32>(0))
                .map_err(|error| error.to_string())
        })
        .unwrap();
        assert_eq!(value, 1);
        assert_eq!(before, after);
    }

    #[test]
    fn inconsistent_snapshot_returns_retry_marker_instead_of_successful_page() {
        let (_dir, db, _path) =
            database("CREATE TABLE sample(id INTEGER); INSERT INTO sample VALUES(1);");
        let error = db
            .write_tx(TransactionBehavior::Deferred, |transaction| {
                page_with_revision(transaction, "epoch", |_| {
                    // Simulate a read callback/counter source that changed its snapshot.
                    // No successful page may escape, and the error rolls the write back.
                    transaction.execute("UPDATE sample SET id=2", []).unwrap();
                    Ok(())
                })
            })
            .unwrap_err();
        assert!(error.contains("[TASK_QUERY_SNAPSHOT_CHANGED]"));
        assert_eq!(
            db.connection()
                .unwrap()
                .query_row("SELECT id FROM sample", [], |row| row.get::<_, i32>(0))
                .unwrap(),
            1
        );
    }
}
