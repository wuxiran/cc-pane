use crate::models::{
    UsageActivityDay, UsageLongestSession, UsageModelDayPoint, UsageModelDelta, UsageScanState,
    UsageSessionRecord, UsageStatsDelta, UsageStatsRow, UsageTotals,
};
use crate::repository::Database;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use std::sync::Arc;
use tracing::error;

/// PTY 实时累加字符数的 source_path 固定 sentinel。
/// 与 jsonl 绝对路径区分，保证 UNIQUE(date, cli, workspace, source_path) 不冲突。
pub const PTY_INPUT_SOURCE: &str = "_pty";

pub struct UsageStatsRepository {
    db: Arc<Database>,
}

impl UsageStatsRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    /// 写入/覆盖单个 jsonl 文件在某日期的聚合（幂等）。
    /// 重复扫描同一份文件直接覆盖该 (date, cli, ws, path) 行，不会累加 → 重启/重扫安全。
    pub fn upsert_jsonl_stats(
        &self,
        source_path: &str,
        delta: &UsageStatsDelta,
    ) -> Result<(), String> {
        self.db
            .write(|conn| upsert_jsonl_stats_on(conn, source_path, delta, &Utc::now().to_rfc3339()))
    }

    /// 用一份文件的完整扫描结果整体替换它在三张表里的数据（单事务）：
    /// 先删该文件全部旧行，再写日聚合 / 模型聚合 / 会话跨度。
    pub fn replace_file_usage(
        &self,
        source_path: &str,
        deltas: &[UsageStatsDelta],
        model_deltas: &[UsageModelDelta],
        session: Option<&UsageSessionRecord>,
    ) -> Result<(), String> {
        self.db.write_tx(rusqlite::TransactionBehavior::Deferred, |tx| {
        let now = Utc::now().to_rfc3339();
        delete_file_rows_on(tx, source_path)?;
        for delta in deltas {
            upsert_jsonl_stats_on(tx, source_path, delta, &now)?;
        }
        for delta in model_deltas {
            if delta.token_total() == 0 {
                continue;
            }
            tx.execute(
                "INSERT INTO usage_model_stats (
                    date, cli_tool, workspace_name, source_path, model,
                    token_input, token_output, token_cache_read, token_cache_creation, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(date, cli_tool, workspace_name, source_path, model) DO UPDATE SET
                    token_input = excluded.token_input,
                    token_output = excluded.token_output,
                    token_cache_read = excluded.token_cache_read,
                    token_cache_creation = excluded.token_cache_creation,
                    updated_at = excluded.updated_at",
                params![
                    delta.date,
                    delta.cli_tool,
                    delta.workspace_name,
                    source_path,
                    delta.model,
                    delta.token_input as i64,
                    delta.token_output as i64,
                    delta.token_cache_read as i64,
                    delta.token_cache_creation as i64,
                    now,
                ],
            )
            .map_err(|e| {
                error!(table = "usage_model_stats", source = source_path, err = %e, "SQL insert model stats failed");
                e.to_string()
            })?;
        }
        if let Some(session) = session {
            tx.execute(
                "INSERT OR REPLACE INTO usage_sessions (
                    source_path, cli_tool, workspace_name, started_at_ms, ended_at_ms,
                    end_date, turn_count, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    source_path,
                    session.cli_tool,
                    session.workspace_name,
                    session.started_at_ms,
                    session.ended_at_ms,
                    session.end_date,
                    session.turn_count as i64,
                    now,
                ],
            )
            .map_err(|e| {
                error!(table = "usage_sessions", source = source_path, err = %e, "SQL insert session failed");
                e.to_string()
            })?;
        }
        Ok(())
        })
    }

    /// 批量覆盖某 jsonl 文件的多个日期聚合。
    pub fn upsert_jsonl_stats_batch(
        &self,
        source_path: &str,
        deltas: &[UsageStatsDelta],
    ) -> Result<(), String> {
        for delta in deltas {
            self.upsert_jsonl_stats(source_path, delta)?;
        }
        Ok(())
    }

    /// 删除某 jsonl 文件在所有统计表里的行（重扫前先清空再写，保证与文件当前状态一致）。
    pub fn delete_jsonl_stats(&self, source_path: &str) -> Result<(), String> {
        self.db.write(|conn| delete_file_rows_on(conn, source_path))
    }

    /// PTY 字符输入累加（30s flush 调用）。source_path 固定 `_pty`，
    /// char_count 用 += 增量累加；token 字段 0（PTY 不贡献 token）。
    pub fn upsert_pty_input(&self, delta: &UsageStatsDelta) -> Result<(), String> {
        if delta.char_count == 0 {
            return Ok(());
        }

        self.db.write(|conn| {
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO usage_stats (
                date, cli_tool, workspace_name, source_path,
                char_count, token_input, token_output,
                token_cache_read, token_cache_creation, updated_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 0, ?6)
             ON CONFLICT(date, cli_tool, workspace_name, source_path) DO UPDATE SET
                char_count = char_count + excluded.char_count,
                updated_at = excluded.updated_at",
            params![
                delta.date,
                delta.cli_tool,
                delta.workspace_name,
                PTY_INPUT_SOURCE,
                delta.char_count as i64,
                now,
            ],
        )
        .map_err(|e| {
            error!(table = "usage_stats", source = PTY_INPUT_SOURCE, err = %e, "SQL upsert_pty_input failed");
            e.to_string()
        })?;
        Ok(())
        })
    }

    /// 批量 PTY 输入累加。
    pub fn upsert_pty_inputs(&self, deltas: &[UsageStatsDelta]) -> Result<(), String> {
        for delta in deltas {
            self.upsert_pty_input(delta)?;
        }
        Ok(())
    }

    pub fn query_rows(
        &self,
        start_date: &str,
        workspace_filter: Option<&str>,
    ) -> Result<Vec<UsageStatsRow>, String> {
        self.db.read(|conn| {
            let mut rows = Vec::new();

            if let Some(workspace) = workspace_filter {
                let mut stmt = conn
                    .prepare(
                        "SELECT date, cli_tool,
                        SUM(char_count),
                        SUM(token_input),
                        SUM(token_output),
                        SUM(token_cache_read),
                        SUM(token_cache_creation)
                     FROM usage_stats
                     WHERE date >= ?1 AND workspace_name = ?2
                     GROUP BY date, cli_tool
                     ORDER BY date ASC",
                    )
                    .map_err(|e| e.to_string())?;
                let mapped = stmt
                    .query_map(params![start_date, workspace], row_to_usage_stats_row)
                    .map_err(|e| e.to_string())?;
                for row in mapped {
                    rows.push(row.map_err(|e| e.to_string())?);
                }
            } else {
                let mut stmt = conn
                    .prepare(
                        "SELECT date, cli_tool,
                        SUM(char_count),
                        SUM(token_input),
                        SUM(token_output),
                        SUM(token_cache_read),
                        SUM(token_cache_creation)
                     FROM usage_stats
                     WHERE date >= ?1
                     GROUP BY date, cli_tool
                     ORDER BY date ASC",
                    )
                    .map_err(|e| e.to_string())?;
                let mapped = stmt
                    .query_map(params![start_date], row_to_usage_stats_row)
                    .map_err(|e| e.to_string())?;
                for row in mapped {
                    rows.push(row.map_err(|e| e.to_string())?);
                }
            }

            Ok(rows)
        })
    }

    /// 热力图：每日 token 合计与用户提问数（含 PTY 行，它们 token/turn 为 0 不影响结果）。
    pub fn query_activity_days(
        &self,
        start_date: &str,
        workspace_filter: Option<&str>,
    ) -> Result<Vec<UsageActivityDay>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT date,
                    SUM(token_input + token_output + token_cache_read + token_cache_creation),
                    SUM(turn_count)
                 FROM usage_stats
                 WHERE date >= ?1 AND (?2 IS NULL OR workspace_name = ?2)
                 GROUP BY date
                 ORDER BY date ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![start_date, workspace_filter], |row| {
                    Ok(UsageActivityDay {
                        date: row.get(0)?,
                        tokens: i64_to_u64(row.get(1)?),
                        turns: i64_to_u64(row.get(2)?),
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        })
    }

    /// 模型趋势：每日每模型 token 合计（稀疏）。
    pub fn query_model_days(
        &self,
        start_date: &str,
        workspace_filter: Option<&str>,
    ) -> Result<Vec<UsageModelDayPoint>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT date, model,
                    SUM(token_input + token_output + token_cache_read + token_cache_creation)
                 FROM usage_model_stats
                 WHERE date >= ?1 AND (?2 IS NULL OR workspace_name = ?2)
                 GROUP BY date, model
                 ORDER BY date ASC, model ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![start_date, workspace_filter], |row| {
                    Ok(UsageModelDayPoint {
                        date: row.get(0)?,
                        model: row.get(1)?,
                        tokens: i64_to_u64(row.get(2)?),
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        })
    }

    /// 会话统计：区间内结束的会话数，以及其中跨度最长的一次。
    pub fn query_session_summary(
        &self,
        start_date: &str,
        workspace_filter: Option<&str>,
    ) -> Result<(u64, Option<UsageLongestSession>), String> {
        self.db.read(|conn| {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM usage_sessions
                 WHERE end_date >= ?1 AND (?2 IS NULL OR workspace_name = ?2)",
                    params![start_date, workspace_filter],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let longest = conn
                .query_row(
                    "SELECT cli_tool, started_at_ms, ended_at_ms FROM usage_sessions
                 WHERE end_date >= ?1 AND (?2 IS NULL OR workspace_name = ?2)
                 ORDER BY (ended_at_ms - started_at_ms) DESC, ended_at_ms DESC
                 LIMIT 1",
                    params![start_date, workspace_filter],
                    |row| {
                        let started_at_ms: i64 = row.get(1)?;
                        let ended_at_ms: i64 = row.get(2)?;
                        Ok(UsageLongestSession {
                            cli_tool: row.get(0)?,
                            started_at_ms,
                            ended_at_ms,
                            duration_ms: (ended_at_ms - started_at_ms).max(0),
                        })
                    },
                )
                .optional()
                .map_err(|e| e.to_string())?;
            Ok((i64_to_u64(count), longest))
        })
    }

    pub fn list_workspaces(&self) -> Result<Vec<String>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT DISTINCT workspace_name
                 FROM usage_stats
                 ORDER BY CASE WHEN workspace_name = '_global' THEN 0 ELSE 1 END, workspace_name",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        })
    }

    pub fn get_scan_state(&self, jsonl_path: &str) -> Result<Option<UsageScanState>, String> {
        self.db.read(|conn| {
            conn.query_row(
                "SELECT jsonl_path, last_byte_offset, last_mtime_ms, scanned_at
             FROM usage_scan_state
             WHERE jsonl_path = ?1",
                params![jsonl_path],
                |row| {
                    let offset: i64 = row.get(1)?;
                    Ok(UsageScanState {
                        jsonl_path: row.get(0)?,
                        last_byte_offset: offset.max(0) as u64,
                        last_mtime_ms: row.get(2)?,
                        scanned_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    /// 清空全部扫描状态：统计算法变更时强制下一轮全量重扫，
    /// usage_stats 行随重扫被 REPLACE 重算（幂等设计兜底，无需数据迁移）。
    pub fn clear_all_scan_states(&self) -> Result<(), String> {
        self.db.write(|conn| {
            conn.execute("DELETE FROM usage_scan_state", [])
            .map_err(|e| {
                error!(table = "usage_scan_state", err = %e, "SQL clear_all_scan_states failed");
                e.to_string()
            })?;
            Ok(())
        })
    }

    pub fn upsert_scan_state(
        &self,
        jsonl_path: &str,
        last_byte_offset: u64,
        last_mtime_ms: i64,
    ) -> Result<(), String> {
        self.db.write(|conn| {
        let scanned_at = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO usage_scan_state (
                jsonl_path, last_byte_offset, last_mtime_ms, scanned_at
             )
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(jsonl_path) DO UPDATE SET
                last_byte_offset = excluded.last_byte_offset,
                last_mtime_ms = excluded.last_mtime_ms,
                scanned_at = excluded.scanned_at",
            params![
                jsonl_path,
                last_byte_offset as i64,
                last_mtime_ms,
                scanned_at,
            ],
        )
        .map_err(|e| {
            error!(table = "usage_scan_state", path = %jsonl_path, err = %e, "SQL upsert_scan_state failed");
            e.to_string()
        })?;
        Ok(())
        })
    }
}

fn upsert_jsonl_stats_on(
    conn: &crate::repository::DbWrite<'_>,
    source_path: &str,
    delta: &UsageStatsDelta,
    now: &str,
) -> Result<(), String> {
    // jsonl 路径下 char_count 恒为 0，is_empty 等价于 "token 与提问数全 0"
    if delta.is_empty() {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO usage_stats (
            date, cli_tool, workspace_name, source_path,
            char_count, token_input, token_output,
            token_cache_read, token_cache_creation, turn_count, updated_at
         )
         VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(date, cli_tool, workspace_name, source_path) DO UPDATE SET
            token_input = excluded.token_input,
            token_output = excluded.token_output,
            token_cache_read = excluded.token_cache_read,
            token_cache_creation = excluded.token_cache_creation,
            turn_count = excluded.turn_count,
            updated_at = excluded.updated_at",
        params![
            delta.date,
            delta.cli_tool,
            delta.workspace_name,
            source_path,
            delta.token_input as i64,
            delta.token_output as i64,
            delta.token_cache_read as i64,
            delta.token_cache_creation as i64,
            delta.turn_count as i64,
            now,
        ],
    )
    .map_err(|e| {
        error!(table = "usage_stats", source = source_path, err = %e, "SQL upsert_jsonl_stats failed");
        e.to_string()
    })?;
    Ok(())
}

fn delete_file_rows_on(
    conn: &crate::repository::DbWrite<'_>,
    source_path: &str,
) -> Result<(), String> {
    for sql in [
        "DELETE FROM usage_stats WHERE source_path = ?1",
        "DELETE FROM usage_model_stats WHERE source_path = ?1",
        "DELETE FROM usage_sessions WHERE source_path = ?1",
    ] {
        conn.execute(sql, params![source_path]).map_err(|e| {
            error!(source = source_path, err = %e, "SQL delete usage file rows failed");
            e.to_string()
        })?;
    }
    Ok(())
}

fn row_to_usage_stats_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageStatsRow> {
    Ok(UsageStatsRow {
        date: row.get(0)?,
        cli_tool: row.get(1)?,
        totals: UsageTotals {
            char_count: i64_to_u64(row.get(2)?),
            token_input: i64_to_u64(row.get(3)?),
            token_output: i64_to_u64(row.get(4)?),
            token_cache_read: i64_to_u64(row.get(5)?),
            token_cache_creation: i64_to_u64(row.get(6)?),
        },
    })
}

fn i64_to_u64(value: i64) -> u64 {
    value.max(0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> UsageStatsRepository {
        let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
        UsageStatsRepository::new(db)
    }

    fn token_delta(token_input: u64) -> UsageStatsDelta {
        UsageStatsDelta {
            date: "2026-05-23".to_string(),
            cli_tool: "codex".to_string(),
            workspace_name: "main".to_string(),
            char_count: 0,
            token_input,
            token_output: 0,
            token_cache_read: 0,
            token_cache_creation: 0,
            turn_count: 0,
        }
    }

    #[test]
    fn upsert_jsonl_stats_is_idempotent_for_same_path() {
        let repo = repo();
        // 第一次扫描某文件
        repo.upsert_jsonl_stats("/path/a.jsonl", &token_delta(100))
            .expect("first upsert");
        // 第二次扫描相同文件（内容更新到 250）— 应覆盖不累加
        repo.upsert_jsonl_stats("/path/a.jsonl", &token_delta(250))
            .expect("second upsert");

        let rows = repo
            .query_rows("2026-05-01", Some("main"))
            .expect("query rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].totals.token_input, 250,
            "second upsert should REPLACE, not accumulate"
        );
    }

    #[test]
    fn upsert_jsonl_stats_different_paths_sum_via_query() {
        let repo = repo();
        repo.upsert_jsonl_stats("/path/a.jsonl", &token_delta(100))
            .expect("upsert a");
        repo.upsert_jsonl_stats("/path/b.jsonl", &token_delta(50))
            .expect("upsert b");

        let rows = repo
            .query_rows("2026-05-01", Some("main"))
            .expect("query rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].totals.token_input, 150,
            "GROUP BY should SUM across source_path"
        );
    }

    #[test]
    fn upsert_pty_input_accumulates() {
        let repo = repo();
        let mut delta = UsageStatsDelta {
            date: "2026-05-23".to_string(),
            cli_tool: "claude".to_string(),
            workspace_name: "main".to_string(),
            char_count: 100,
            token_input: 0,
            token_output: 0,
            token_cache_read: 0,
            token_cache_creation: 0,
            turn_count: 0,
        };
        repo.upsert_pty_input(&delta).expect("first pty input");
        delta.char_count = 75;
        repo.upsert_pty_input(&delta).expect("second pty input");

        let rows = repo
            .query_rows("2026-05-01", Some("main"))
            .expect("query rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].totals.char_count, 175,
            "pty input should ADD, not REPLACE"
        );
    }

    #[test]
    fn jsonl_and_pty_coexist_in_same_date_workspace() {
        let repo = repo();
        // jsonl 贡献 token
        repo.upsert_jsonl_stats(
            "/path/x.jsonl",
            &UsageStatsDelta {
                date: "2026-05-23".to_string(),
                cli_tool: "claude".to_string(),
                workspace_name: "main".to_string(),
                char_count: 0,
                token_input: 500,
                token_output: 200,
                token_cache_read: 0,
                token_cache_creation: 0,
                turn_count: 0,
            },
        )
        .expect("jsonl upsert");
        // PTY 贡献 char
        repo.upsert_pty_input(&UsageStatsDelta {
            date: "2026-05-23".to_string(),
            cli_tool: "claude".to_string(),
            workspace_name: "main".to_string(),
            char_count: 42,
            token_input: 0,
            token_output: 0,
            token_cache_read: 0,
            token_cache_creation: 0,
            turn_count: 0,
        })
        .expect("pty upsert");

        let rows = repo
            .query_rows("2026-05-01", Some("main"))
            .expect("query rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].totals.token_input, 500);
        assert_eq!(rows[0].totals.token_output, 200);
        assert_eq!(rows[0].totals.char_count, 42);
    }

    fn activity_delta(date: &str, ws: &str, tokens: u64, turns: u64) -> UsageStatsDelta {
        UsageStatsDelta {
            date: date.to_string(),
            cli_tool: "claude".to_string(),
            workspace_name: ws.to_string(),
            token_input: tokens,
            turn_count: turns,
            ..UsageStatsDelta::default()
        }
    }

    fn model_delta(date: &str, ws: &str, model: &str, tokens: u64) -> UsageModelDelta {
        UsageModelDelta {
            date: date.to_string(),
            cli_tool: "claude".to_string(),
            workspace_name: ws.to_string(),
            model: model.to_string(),
            token_output: tokens,
            ..UsageModelDelta::default()
        }
    }

    fn session(ws: &str, start: i64, end: i64, end_date: &str) -> UsageSessionRecord {
        UsageSessionRecord {
            cli_tool: "claude".to_string(),
            workspace_name: ws.to_string(),
            started_at_ms: start,
            ended_at_ms: end,
            end_date: end_date.to_string(),
            turn_count: 1,
        }
    }

    #[test]
    fn replace_file_usage_writes_all_tables_and_queries_aggregate() {
        let repo = repo();
        repo.replace_file_usage(
            "/a.jsonl",
            &[
                activity_delta("2026-12-01", "main", 100, 3),
                // 只有提问、没有 token 的一天也要保存
                activity_delta("2026-12-02", "main", 0, 1),
            ],
            &[
                model_delta("2026-12-01", "main", "opus", 60),
                model_delta("2026-12-01", "main", "sonnet", 40),
            ],
            Some(&session("main", 0, 5_000, "2026-12-02")),
        )
        .expect("replace a");
        repo.replace_file_usage(
            "/b.jsonl",
            &[activity_delta("2026-12-01", "side", 50, 2)],
            &[model_delta("2026-12-01", "side", "opus", 50)],
            Some(&session("side", 0, 9_000, "2026-12-01")),
        )
        .expect("replace b");

        let days = repo.query_activity_days("2026-11-01", None).expect("days");
        let days: Vec<_> = days
            .iter()
            .map(|d| (d.date.as_str(), d.tokens, d.turns))
            .collect();
        assert_eq!(days, [("2026-12-01", 150, 5), ("2026-12-02", 0, 1)]);

        let models = repo.query_model_days("2026-11-01", None).expect("models");
        let models: Vec<_> = models
            .iter()
            .map(|m| (m.model.as_str(), m.tokens))
            .collect();
        assert_eq!(models, [("opus", 110), ("sonnet", 40)]);

        let (count, longest) = repo
            .query_session_summary("2026-11-01", None)
            .expect("sessions");
        assert_eq!(count, 2);
        assert_eq!(longest.expect("longest").duration_ms, 9_000);

        let (count, longest) = repo
            .query_session_summary("2026-11-01", Some("main"))
            .expect("filtered sessions");
        assert_eq!(count, 1);
        assert_eq!(longest.expect("longest").duration_ms, 5_000);
        let main_days = repo
            .query_activity_days("2026-11-01", Some("main"))
            .expect("filtered days");
        assert_eq!(main_days[0].tokens, 100);
    }

    #[test]
    fn replace_file_usage_drops_stale_rows_of_the_same_file() {
        let repo = repo();
        repo.replace_file_usage(
            "/a.jsonl",
            &[activity_delta("2026-12-01", "main", 100, 3)],
            &[model_delta("2026-12-01", "main", "opus", 100)],
            Some(&session("main", 0, 5_000, "2026-12-01")),
        )
        .expect("first scan");
        repo.replace_file_usage(
            "/a.jsonl",
            &[activity_delta("2026-12-03", "main", 7, 1)],
            &[model_delta("2026-12-03", "main", "sonnet", 7)],
            None,
        )
        .expect("rescan");

        let days = repo.query_activity_days("2026-11-01", None).expect("days");
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].date, "2026-12-03");
        let models = repo.query_model_days("2026-11-01", None).expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model, "sonnet");
        let (count, longest) = repo.query_session_summary("2026-11-01", None).unwrap();
        assert_eq!((count, longest), (0, None));

        repo.delete_jsonl_stats("/a.jsonl").expect("delete");
        assert!(repo
            .query_model_days("2026-11-01", None)
            .unwrap()
            .is_empty());
    }
}
