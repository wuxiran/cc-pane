use crate::models::{SessionIndexEntry, SessionIndexQuery, SessionIndexScope, SessionScanState};
use crate::repository::Database;
use chrono::Utc;
use rusqlite::{params, params_from_iter, types::Value, OptionalExtension};
use std::sync::Arc;

const SESSION_COLUMNS: &str = "
    session_id, cli_tool, file_path, cwd, project_path_norm, project_name,
    workspace_name, first_prompt, last_summary, message_count, mtime_ms,
    size, source, wsl_distro, updated_at, title";
const ALGO_VERSION_KEY: &str = "_algo_version";
const MAX_LOOKUP_IDS: usize = 200;

pub struct SessionIndexRepository {
    db: Arc<Database>,
}

impl SessionIndexRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn upsert_session(&self, entry: &SessionIndexEntry) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "INSERT INTO session_index (
                session_id, cli_tool, file_path, cwd, project_path_norm, project_name,
                workspace_name, first_prompt, last_summary, message_count, mtime_ms,
                size, source, wsl_distro, updated_at, title
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16
             ) ON CONFLICT(session_id) DO UPDATE SET
                cli_tool = excluded.cli_tool,
                file_path = excluded.file_path,
                cwd = excluded.cwd,
                project_path_norm = excluded.project_path_norm,
                project_name = excluded.project_name,
                workspace_name = excluded.workspace_name,
                first_prompt = excluded.first_prompt,
                last_summary = excluded.last_summary,
                message_count = excluded.message_count,
                mtime_ms = excluded.mtime_ms,
                size = excluded.size,
                source = excluded.source,
                wsl_distro = excluded.wsl_distro,
                updated_at = excluded.updated_at,
                title = excluded.title",
                params![
                    entry.session_id,
                    entry.cli_tool,
                    entry.file_path,
                    entry.cwd,
                    entry.project_path_norm,
                    entry.project_name,
                    entry.workspace_name,
                    entry.first_prompt,
                    entry.last_summary,
                    entry.message_count as i64,
                    entry.mtime_ms,
                    entry.size as i64,
                    entry.source,
                    entry.wsl_distro,
                    entry.updated_at,
                    entry.title,
                ],
            )
            .map_err(|error| error.to_string())?;
            Ok(())
        })
    }

    pub fn list_sessions_indexed(
        &self,
        query: &SessionIndexQuery,
    ) -> Result<Vec<SessionIndexEntry>, String> {
        let mut sql = format!("SELECT {SESSION_COLUMNS} FROM session_index WHERE 1 = 1");
        let mut values = Vec::<Value>::new();
        match &query.scope {
            SessionIndexScope::All => {}
            SessionIndexScope::Workspace(name) => {
                sql.push_str(" AND workspace_name = ?");
                values.push(name.trim().to_string().into());
            }
            SessionIndexScope::Project(path) => {
                sql.push_str(" AND project_path_norm = ?");
                values.push(path.trim().to_string().into());
            }
        }
        if let Some(search) = query
            .query
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            sql.push_str(" AND (first_prompt LIKE ? OR title LIKE ? OR last_summary LIKE ? OR session_id LIKE ?)");
            let pattern = format!("%{search}%");
            values.extend([
                pattern.clone().into(),
                pattern.clone().into(),
                pattern.clone().into(),
                pattern.into(),
            ]);
        }
        if let Some(cli) = query
            .cli_filter
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            sql.push_str(" AND cli_tool = ?");
            values.push(cli.to_string().into());
        }
        sql.push_str(" ORDER BY mtime_ms DESC LIMIT ? OFFSET ?");
        values.push((query.limit.clamp(1, 500) as i64).into());
        values.push((query.offset as i64).into());

        self.db.read(|conn| {
            let mut stmt = conn.prepare(&sql).map_err(|error| error.to_string())?;
            let rows = stmt
                .query_map(params_from_iter(values.iter()), map_session_entry)
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())
        })
    }

    /// 按会话 id 精确取索引条目（侧栏会话卡按 resumeId 取标题/首条提问用）。
    /// 只读 SQLite，不碰转录文件；空 id 会被跳过，最多取 `MAX_LOOKUP_IDS` 个。
    pub fn get_sessions_by_ids(&self, ids: &[String]) -> Result<Vec<SessionIndexEntry>, String> {
        let ids: Vec<&str> = ids
            .iter()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .take(MAX_LOOKUP_IDS)
            .collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; ids.len()].join(", ");
        let sql = format!(
            "SELECT {SESSION_COLUMNS} FROM session_index WHERE session_id IN ({placeholders})"
        );
        self.db.read(|conn| {
            let mut stmt = conn.prepare(&sql).map_err(|error| error.to_string())?;
            let rows = stmt
                .query_map(params_from_iter(ids.iter()), map_session_entry)
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())
        })
    }

    pub fn get_scan_state(&self, file_path: &str) -> Result<Option<SessionScanState>, String> {
        self.db.read(|conn| {
            conn.query_row(
                "SELECT file_path, mtime_ms, size, scanned_at
             FROM session_scan_state WHERE file_path = ?1",
                [file_path],
                |row| {
                    let size: i64 = row.get(2)?;
                    Ok(SessionScanState {
                        file_path: row.get(0)?,
                        mtime_ms: row.get(1)?,
                        size: size.max(0) as u64,
                        scanned_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())
        })
    }

    pub fn upsert_scan_state(
        &self,
        file_path: &str,
        mtime_ms: i64,
        size: u64,
    ) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute(
                "INSERT INTO session_scan_state (file_path, mtime_ms, size, scanned_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(file_path) DO UPDATE SET
                mtime_ms = excluded.mtime_ms,
                size = excluded.size,
                scanned_at = excluded.scanned_at",
                params![file_path, mtime_ms, size as i64, Utc::now().to_rfc3339()],
            )
            .map_err(|error| error.to_string())?;
            Ok(())
        })
    }

    /// 记下一个从 hook 学到的转录根目录；返回 true 表示是新目录。
    pub fn learn_root(&self, cli_tool: &str, path: &str) -> Result<bool, String> {
        self.db.write(|conn| {
            let inserted = conn
                .execute(
                    "INSERT OR IGNORE INTO session_learned_roots (path, cli_tool, learned_at)
                 VALUES (?1, ?2, ?3)",
                    params![path, cli_tool, Utc::now().to_rfc3339()],
                )
                .map_err(|error| error.to_string())?;
            Ok(inserted > 0)
        })
    }

    /// 已学到的转录根目录：`(cli_tool, path)`。
    pub fn learned_roots(&self) -> Result<Vec<(String, String)>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare("SELECT cli_tool, path FROM session_learned_roots ORDER BY learned_at")
                .map_err(|error| error.to_string())?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())
        })
    }

    /// 返回 true 表示版本未变；false 表示已清缓存、下轮必须全量重扫。
    pub fn ensure_scan_algo_version(&self, version: u64) -> Result<bool, String> {
        let current = self
            .get_scan_state(ALGO_VERSION_KEY)?
            .map(|state| state.size);
        if current == Some(version) {
            return Ok(true);
        }

        self.db
            .write_tx(rusqlite::TransactionBehavior::Deferred, |tx| {
                tx.execute("DELETE FROM session_index", [])
                    .map_err(|error| error.to_string())?;
                tx.execute("DELETE FROM session_scan_state", [])
                    .map_err(|error| error.to_string())?;
                tx.execute(
                    "INSERT INTO session_scan_state (file_path, mtime_ms, size, scanned_at)
             VALUES (?1, 0, ?2, ?3)",
                    params![ALGO_VERSION_KEY, version as i64, Utc::now().to_rfc3339()],
                )
                .map_err(|error| error.to_string())?;

                Ok(false)
            })
    }
}

fn map_session_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionIndexEntry> {
    let message_count: i64 = row.get(9)?;
    let size: i64 = row.get(11)?;
    Ok(SessionIndexEntry {
        session_id: row.get(0)?,
        cli_tool: row.get(1)?,
        file_path: row.get(2)?,
        cwd: row.get(3)?,
        project_path_norm: row.get(4)?,
        project_name: row.get(5)?,
        workspace_name: row.get(6)?,
        first_prompt: row.get(7)?,
        last_summary: row.get(8)?,
        message_count: message_count.max(0) as u64,
        mtime_ms: row.get(10)?,
        size: size.max(0) as u64,
        source: row.get(12)?,
        wsl_distro: row.get(13)?,
        updated_at: row.get(14)?,
        title: row.get(15)?,
        provider_id: None,
        provider_account_id: None,
        provider_account_name: None,
    })
}

#[cfg(test)]
#[path = "session_index_repo_tests.rs"]
mod tests;
