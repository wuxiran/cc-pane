//! 标签定时任务（V57，docs/127）：`tab_schedules` / `tab_schedule_runs` 的读写。
//!
//! 桌面、daemon、cc-panes-web 三个进程都会写，改动一律按 `updated_at` 做比较后写入
//! （[`TabScheduleRepository::update_if_unchanged`]），由服务层重试。
use crate::models::tab_schedule::{TabKind, TabSchedule, TabScheduleRun};
use crate::repository::Database;
use crate::utils::{AppError, AppResult};
use rusqlite::{params, OptionalExtension, Row};
use std::sync::Arc;

/// 每条定时最多留多少条运行记录。
pub const MAX_RUNS_PER_TAB_SCHEDULE: i64 = 50;

const COLUMNS: &str = "id, tab_id, tab_title, tab_kind, pane_id, session_id, project_path,
    cli_tool, name, prompt, rule_json, options_json, enabled, next_run_at, queued_for,
    run_requested_at, last_run_at, run_count, anchor_at, closed_at, deleted_at, created_by,
    created_at, updated_at";

const RUN_COLUMNS: &str =
    "id, schedule_id, tab_id, scheduled_for, fired_at, status, session_id, detail, trigger_kind";

fn db_err(context: &str, error: rusqlite::Error) -> AppError {
    AppError::from(format!("{context}: {error}"))
}

fn json_err(error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn map_schedule(row: &Row<'_>) -> rusqlite::Result<TabSchedule> {
    let rule: String = row.get(10)?;
    let options: String = row.get(11)?;
    Ok(TabSchedule {
        id: row.get(0)?,
        tab_id: row.get(1)?,
        tab_title: row.get(2)?,
        tab_kind: TabKind::parse(&row.get::<_, String>(3)?),
        pane_id: row.get(4)?,
        session_id: row.get(5)?,
        project_path: row.get(6)?,
        cli_tool: row.get(7)?,
        name: row.get(8)?,
        prompt: row.get(9)?,
        rule: serde_json::from_str(&rule).map_err(json_err)?,
        options: serde_json::from_str(&options).map_err(json_err)?,
        enabled: row.get::<_, i64>(12)? != 0,
        next_run_at: row.get(13)?,
        queued_for: row.get(14)?,
        run_requested_at: row.get(15)?,
        last_run_at: row.get(16)?,
        run_count: u32::try_from(row.get::<_, i64>(17)?).unwrap_or(0),
        anchor_at: row.get(18)?,
        closed_at: row.get(19)?,
        deleted_at: row.get(20)?,
        created_by: row.get(21)?,
        created_at: row.get(22)?,
        updated_at: row.get(23)?,
    })
}

fn map_run(row: &Row<'_>) -> rusqlite::Result<TabScheduleRun> {
    Ok(TabScheduleRun {
        id: row.get(0)?,
        schedule_id: row.get(1)?,
        tab_id: row.get(2)?,
        scheduled_for: row.get(3)?,
        fired_at: row.get(4)?,
        status: row.get(5)?,
        session_id: row.get(6)?,
        detail: row.get(7)?,
        trigger: row.get(8)?,
    })
}

fn rule_and_options(schedule: &TabSchedule) -> AppResult<(String, String)> {
    let encode = |error: serde_json::Error| AppError::from(error.to_string());
    Ok((
        serde_json::to_string(&schedule.rule).map_err(encode)?,
        serde_json::to_string(&schedule.options).map_err(encode)?,
    ))
}

pub struct TabScheduleRepository {
    db: Arc<Database>,
}

impl TabScheduleRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    pub fn insert(&self, s: &TabSchedule) -> AppResult<()> {
        let (rule, options) = rule_and_options(s)?;
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO tab_schedules ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                     ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22,
                     ?23, ?24)"
                ),
                params![
                    s.id,
                    s.tab_id,
                    s.tab_title,
                    s.tab_kind.as_str(),
                    s.pane_id,
                    s.session_id,
                    s.project_path,
                    s.cli_tool,
                    s.name,
                    s.prompt,
                    rule,
                    options,
                    s.enabled as i64,
                    s.next_run_at,
                    s.queued_for,
                    s.run_requested_at,
                    s.last_run_at,
                    i64::from(s.run_count),
                    s.anchor_at,
                    s.closed_at,
                    s.deleted_at,
                    s.created_by,
                    s.created_at,
                    s.updated_at,
                ],
            )
            .map_err(|e| db_err("Failed to insert tab schedule", e))?;
            Ok(())
        })
    }

    /// 只有库里那一行还是 `expected`（读出来时的 `updated_at`）才写。返回是否写成。
    pub fn update_if_unchanged(&self, s: &TabSchedule, expected: &str) -> AppResult<bool> {
        let (rule, options) = rule_and_options(s)?;
        self.db.write(|conn| {
            let changed = conn
                .execute(
                    "UPDATE tab_schedules SET tab_id = ?2, session_id = ?3, name = ?4,
                        prompt = ?5, rule_json = ?6, options_json = ?7, enabled = ?8,
                        next_run_at = ?9, queued_for = ?10, run_requested_at = ?11,
                        last_run_at = ?12, run_count = ?13, anchor_at = ?14, closed_at = ?15,
                        deleted_at = ?16, updated_at = ?17
                     WHERE id = ?1 AND updated_at = ?18",
                    params![
                        s.id,
                        s.tab_id,
                        s.session_id,
                        s.name,
                        s.prompt,
                        rule,
                        options,
                        s.enabled as i64,
                        s.next_run_at,
                        s.queued_for,
                        s.run_requested_at,
                        s.last_run_at,
                        i64::from(s.run_count),
                        s.anchor_at,
                        s.closed_at,
                        s.deleted_at,
                        s.updated_at,
                        expected,
                    ],
                )
                .map_err(|e| db_err("Failed to update tab schedule", e))?;
            Ok(changed > 0)
        })
    }

    pub fn get(&self, id: &str) -> AppResult<Option<TabSchedule>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!("SELECT {COLUMNS} FROM tab_schedules WHERE id = ?1"),
                [id],
                map_schedule,
            )
            .optional()
            .map_err(|e| db_err("Failed to load tab schedule", e))
        })
    }

    /// 全部未删除的定时（按建立时间）。
    pub fn list(&self) -> AppResult<Vec<TabSchedule>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {COLUMNS} FROM tab_schedules WHERE deleted_at IS NULL
                     ORDER BY created_at, id"
                ))
                .map_err(|e| db_err("Failed to prepare tab schedules", e))?;
            let rows = stmt
                .query_map([], map_schedule)
                .map_err(|e| db_err("Failed to list tab schedules", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read tab schedule row", e))
        })
    }

    /// 任何进程的任何改动都会让它变（行数 + 最近改动时间），桌面据此发刷新事件。
    pub fn fingerprint(&self) -> AppResult<String> {
        self.db.read(|conn| {
            conn.query_row(
                "SELECT COUNT(*) || ':' || COALESCE(MAX(updated_at), '') || ':'
                    || COALESCE(SUM(deleted_at IS NOT NULL), 0) FROM tab_schedules",
                [],
                |row| row.get(0),
            )
            .map_err(|e| db_err("Failed to fingerprint tab schedules", e))
        })
    }

    /// 清掉 `before` 之前关闭 / 删除的定时和它们的运行记录。返回清掉几条。
    pub fn purge(&self, before: &str) -> AppResult<usize> {
        const STALE: &str = "deleted_at < ?1 OR closed_at < ?1";
        let stale: i64 = self.db.read(|conn| {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM tab_schedules WHERE {STALE}"),
                [before],
                |row| row.get(0),
            )
            .map_err(|e| db_err("Failed to count stale tab schedules", e))
        })?;
        if stale == 0 {
            return Ok(0);
        }
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "DELETE FROM tab_schedule_runs WHERE schedule_id IN
                     (SELECT id FROM tab_schedules WHERE {STALE})"
                ),
                [before],
            )
            .map_err(|e| db_err("Failed to purge tab schedule runs", e))?;
            conn.execute(
                &format!("DELETE FROM tab_schedules WHERE {STALE}"),
                [before],
            )
            .map_err(|e| db_err("Failed to purge tab schedules", e))
        })
    }

    pub fn upsert_run(&self, run: &TabScheduleRun) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO tab_schedule_runs ({RUN_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                     ON CONFLICT(id) DO UPDATE SET
                        fired_at = excluded.fired_at,
                        status = excluded.status,
                        session_id = excluded.session_id,
                        detail = excluded.detail"
                ),
                params![
                    run.id,
                    run.schedule_id,
                    run.tab_id,
                    run.scheduled_for,
                    run.fired_at,
                    run.status,
                    run.session_id,
                    run.detail,
                    run.trigger,
                ],
            )
            .map_err(|e| db_err("Failed to record tab schedule run", e))?;
            conn.execute(
                "DELETE FROM tab_schedule_runs WHERE schedule_id = ?1 AND id NOT IN (
                    SELECT id FROM tab_schedule_runs WHERE schedule_id = ?1
                    ORDER BY fired_at DESC, rowid DESC LIMIT ?2
                 )",
                params![run.schedule_id, MAX_RUNS_PER_TAB_SCHEDULE],
            )
            .map_err(|e| db_err("Failed to trim tab schedule runs", e))?;
            Ok(())
        })
    }

    pub fn get_run(&self, id: &str) -> AppResult<Option<TabScheduleRun>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!("SELECT {RUN_COLUMNS} FROM tab_schedule_runs WHERE id = ?1"),
                [id],
                map_run,
            )
            .optional()
            .map_err(|e| db_err("Failed to load tab schedule run", e))
        })
    }

    /// 运行记录，新的在前；`schedule_id` 为空 = 全部。
    pub fn list_runs(&self, schedule_id: Option<&str>) -> AppResult<Vec<TabScheduleRun>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM tab_schedule_runs
                     WHERE ?1 IS NULL OR schedule_id = ?1
                     ORDER BY fired_at DESC, rowid DESC"
                ))
                .map_err(|e| db_err("Failed to prepare tab schedule runs", e))?;
            let rows = stmt
                .query_map([schedule_id], map_run)
                .map_err(|e| db_err("Failed to list tab schedule runs", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read tab schedule run row", e))
        })
    }
}
