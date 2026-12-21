//! Read-only access to a project's legacy history (`<project>/.ccpanes/.cache/history`, or the
//! pre-0.12.10 `<project>/.ccpanes/history`).
//!
//! Local history moved to `<data_dir>/project-cache/<key>/history` (see `utils::project_dirs`).
//! The legacy folder is **never** copied or moved: on a cloud-synced project it can hold tens of
//! thousands of dataless placeholders, and touching them all would force-download each one (and
//! can fail with ESTALE / timeouts). Instead the legacy database is ATTACHed read-only and every
//! read goes through TEMP views that merge both databases (new rows win on `(file_path, id)`).
//! Blob reads fall back to the legacy `blobs/` folder one file at a time. Retention only ever
//! touches the new database and blob folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tracing::debug;

use super::{HistoryFileRepository, CONTENT_DIR, DB_FILE, HISTORY_DIR};
use crate::utils::project_dirs;

const LEGACY_SCHEMA: &str = "legacy";

/// Column availability in the attached legacy database (very old databases lack `branch`).
#[derive(Debug, Clone, Copy)]
pub(super) struct LegacyShape {
    versions_branch: bool,
    labels: bool,
    labels_branch: bool,
    snapshots: bool,
}

/// The legacy history folder of `project_path`, if one with a database exists and it is not
/// the folder we are already using.
pub(super) fn legacy_history_dir(project_path: &Path, current: &Path) -> Option<PathBuf> {
    project_dirs::legacy_entries(project_path, HISTORY_DIR)
        .into_iter()
        .find(|dir| dir.join(DB_FILE).is_file() && !same_dir(dir, current))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    cc_panes_paths::paths_equivalent(a, b)
}

/// ATTACH `<legacy>/history.db` read-only as `legacy`. `None` (logged at debug) when it cannot
/// be read — history then simply shows the new database.
pub(super) fn attach(conn: &Connection, legacy_dir: &Path) -> Option<LegacyShape> {
    let db = legacy_dir.join(DB_FILE);
    // A dataless cloud placeholder would block this open (under the repo-map lock) until the
    // sync client downloads it. Skip it; once the user downloads the folder it is read again.
    if fs::metadata(&db).is_ok_and(|meta| project_dirs::is_cloud_placeholder(&meta)) {
        tracing::info!(db = %db.display(), "legacy history is a cloud placeholder; not attached");
        return None;
    }
    // A cleanly closed database has no `-wal`: open it `immutable` so SQLite creates no
    // `-shm`/`-wal` next to it (nothing is written into the project). A non-empty `-wal`
    // (older build crashed / still running) holds rows not yet in the main file, so read it
    // with plain `mode=ro` first, which needs the `-shm`.
    let has_wal = fs::metadata(legacy_dir.join(format!("{DB_FILE}-wal")))
        .map(|meta| meta.len() > 0)
        .unwrap_or(false);
    let attempts: &[&str] = if has_wal {
        &["mode=ro", "mode=ro&immutable=1"]
    } else {
        &["mode=ro&immutable=1", "mode=ro"]
    };
    for &params in attempts {
        let uri = sqlite_uri(&db, params);
        let attached = conn
            .execute("ATTACH DATABASE ?1 AS legacy", [&uri])
            .and_then(|_| {
                conn.query_row("SELECT COUNT(*) FROM legacy.sqlite_master", [], |row| {
                    row.get::<_, i64>(0)
                })
            })
            .and_then(|_| shape(conn));
        match attached {
            Ok(Some(shape)) => return Some(shape),
            Ok(None) => {
                let _ = conn.execute_batch("DETACH DATABASE legacy");
                return None;
            }
            Err(error) => {
                debug!(%error, db = %db.display(), params, "legacy history not attached");
                let _ = conn.execute_batch("DETACH DATABASE legacy");
            }
        }
    }
    None
}

fn shape(conn: &Connection) -> rusqlite::Result<Option<LegacyShape>> {
    let tables = columns_by_table(conn)?;
    let has = |table: &str| tables.iter().any(|(name, _)| name == table);
    let has_column = |table: &str, column: &str| {
        tables
            .iter()
            .any(|(name, columns)| name == table && columns.iter().any(|c| c == column))
    };
    if !has("file_versions") {
        return Ok(None);
    }
    Ok(Some(LegacyShape {
        versions_branch: has_column("file_versions", "branch"),
        labels: has("labels"),
        labels_branch: has_column("labels", "branch"),
        snapshots: has("label_snapshots"),
    }))
}

fn columns_by_table(conn: &Connection) -> rusqlite::Result<Vec<(String, Vec<String>)>> {
    let mut out = Vec::new();
    for table in ["file_versions", "labels", "label_snapshots"] {
        let mut stmt = conn.prepare(&format!("PRAGMA {LEGACY_SCHEMA}.table_info({table})"))?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<_>>()?;
        if !columns.is_empty() {
            out.push((table.to_string(), columns));
        }
    }
    Ok(out)
}

/// (Re)create the merged read views `all_versions`, `all_labels`, `all_label_snapshots`.
pub(super) fn create_views(conn: &Connection, legacy: Option<LegacyShape>) -> rusqlite::Result<()> {
    conn.execute_batch(
        "DROP VIEW IF EXISTS temp.all_versions;
         DROP VIEW IF EXISTS temp.all_labels;
         DROP VIEW IF EXISTS temp.all_label_snapshots;",
    )?;
    let main_versions =
        "SELECT id, file_path, hash, size, created_at, is_deleted, branch FROM main.file_versions";
    let main_labels = "SELECT id, name, label_type, source, timestamp, branch FROM main.labels";
    let main_snapshots = "SELECT label_id, file_path, version_id FROM main.label_snapshots";
    let Some(shape) = legacy else {
        return conn.execute_batch(&format!(
            "CREATE TEMP VIEW all_versions AS {main_versions};
             CREATE TEMP VIEW all_labels AS {main_labels};
             CREATE TEMP VIEW all_label_snapshots AS {main_snapshots};"
        ));
    };

    let version_branch = if shape.versions_branch {
        "l.branch"
    } else {
        "''"
    };
    let mut sql = format!(
        "CREATE TEMP VIEW all_versions AS {main_versions}
         UNION ALL
         SELECT l.id, l.file_path, l.hash, l.size, l.created_at, l.is_deleted, {version_branch}
         FROM legacy.file_versions l
         WHERE NOT EXISTS (
             SELECT 1 FROM main.file_versions m WHERE m.file_path = l.file_path AND m.id = l.id
         );"
    );
    if shape.labels {
        let label_branch = if shape.labels_branch {
            "l.branch"
        } else {
            "''"
        };
        sql.push_str(&format!(
            "CREATE TEMP VIEW all_labels AS {main_labels}
             UNION ALL
             SELECT l.id, l.name, l.label_type, l.source, l.timestamp, {label_branch}
             FROM legacy.labels l
             WHERE l.id NOT IN (SELECT id FROM main.labels)
               AND l.id NOT IN (SELECT id FROM main.hidden_legacy_labels);"
        ));
    } else {
        sql.push_str(&format!("CREATE TEMP VIEW all_labels AS {main_labels};"));
    }
    if shape.labels && shape.snapshots {
        sql.push_str(&format!(
            "CREATE TEMP VIEW all_label_snapshots AS {main_snapshots}
             UNION ALL
             SELECT s.label_id, s.file_path, s.version_id FROM legacy.label_snapshots s
             WHERE s.label_id NOT IN (SELECT id FROM main.labels);"
        ));
    } else {
        sql.push_str(&format!(
            "CREATE TEMP VIEW all_label_snapshots AS {main_snapshots};"
        ));
    }
    conn.execute_batch(&sql)
}

/// `file:` URI for SQLite (needed for `mode=ro`): forward slashes, `%`/`?`/`#` escaped, a
/// leading `/` before a drive letter, and an empty authority before UNC paths.
pub(super) fn sqlite_uri(path: &Path, params: &str) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file:");
    if raw.starts_with("//") {
        out.push_str("//");
    } else if !raw.starts_with('/') {
        out.push('/');
    }
    for ch in raw.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3f"),
            '#' => out.push_str("%23"),
            _ => out.push(ch),
        }
    }
    out.push('?');
    out.push_str(params);
    out
}

impl HistoryFileRepository {
    /// The legacy history folder currently attached (read-only), if any.
    pub fn legacy_history_path(&self) -> Option<PathBuf> {
        self.legacy_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stop reading the legacy history (before deleting it): DETACH the database and rebuild
    /// the views over the new database only.
    pub fn detach_legacy(&self) -> anyhow::Result<()> {
        let mut legacy = self.legacy_dir.lock().unwrap_or_else(|e| e.into_inner());
        if legacy.is_none() {
            return Ok(());
        }
        let db = self.db.lock().unwrap_or_else(|e| e.into_inner());
        create_views(&db, None)?;
        db.execute_batch("DETACH DATABASE legacy")?;
        *legacy = None;
        Ok(())
    }

    /// Blob bytes by hash: the new blob folder first, then the legacy one.
    pub(super) fn read_blob(&self, hash: &str) -> io::Result<Vec<u8>> {
        match fs::read(self.blob_path(hash)) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match self.legacy_history_path() {
                    Some(legacy) => fs::read(legacy.join(CONTENT_DIR).join(hash)),
                    None => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
