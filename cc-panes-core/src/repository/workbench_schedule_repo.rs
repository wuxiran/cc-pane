//! 工作台定时（V56）：`workbench_schedules` / `workbench_schedule_runs` 的读写。
//! 是 [`WorkbenchRepository`] 的子模块，共用同一个库连接。
use super::{db_err, WorkbenchRepository};
use crate::models::workbench_schedule::{WorkbenchSchedule, WorkbenchScheduleRun};
use crate::utils::{AppError, AppResult};
use rusqlite::{params, OptionalExtension, Row};

/// 每条定时最多留多少条运行记录。
pub const MAX_RUNS_PER_SCHEDULE: i64 = 50;

const SCHEDULE_COLUMNS: &str = "id, task_id, rule_json, options_json, prompt, enabled,
    next_run_at, run_count, queued_for, anchor_at, last_run_at, created_at, updated_at";

const RUN_COLUMNS: &str = "id, schedule_id, task_id, scheduled_for, fired_at, status, action,
    session_id, detail, trigger_kind";

fn json_err(error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn map_schedule(row: &Row<'_>) -> rusqlite::Result<WorkbenchSchedule> {
    let rule: String = row.get(2)?;
    let options: String = row.get(3)?;
    Ok(WorkbenchSchedule {
        id: row.get(0)?,
        task_id: row.get(1)?,
        rule: serde_json::from_str(&rule).map_err(json_err)?,
        options: serde_json::from_str(&options).unwrap_or_default(),
        prompt: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        next_run_at: row.get(6)?,
        run_count: u32::try_from(row.get::<_, i64>(7)?).unwrap_or(0),
        queued_for: row.get(8)?,
        anchor_at: row.get(9)?,
        last_run_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

fn map_run(row: &Row<'_>) -> rusqlite::Result<WorkbenchScheduleRun> {
    Ok(WorkbenchScheduleRun {
        id: row.get(0)?,
        schedule_id: row.get(1)?,
        task_id: row.get(2)?,
        scheduled_for: row.get(3)?,
        fired_at: row.get(4)?,
        status: row.get(5)?,
        action: row.get(6)?,
        session_id: row.get(7)?,
        detail: row.get(8)?,
        trigger: row.get(9)?,
    })
}

impl WorkbenchRepository {
    pub fn upsert_schedule(&self, schedule: &WorkbenchSchedule) -> AppResult<()> {
        let rule = serde_json::to_string(&schedule.rule)
            .map_err(|error| AppError::from(error.to_string()))?;
        let options = serde_json::to_string(&schedule.options)
            .map_err(|error| AppError::from(error.to_string()))?;
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO workbench_schedules ({SCHEDULE_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                     ON CONFLICT(id) DO UPDATE SET
                        task_id = excluded.task_id,
                        rule_json = excluded.rule_json,
                        options_json = excluded.options_json,
                        prompt = excluded.prompt,
                        enabled = excluded.enabled,
                        next_run_at = excluded.next_run_at,
                        run_count = excluded.run_count,
                        queued_for = excluded.queued_for,
                        anchor_at = excluded.anchor_at,
                        last_run_at = excluded.last_run_at,
                        updated_at = excluded.updated_at"
                ),
                params![
                    schedule.id,
                    schedule.task_id,
                    rule,
                    options,
                    schedule.prompt,
                    schedule.enabled as i64,
                    schedule.next_run_at,
                    i64::from(schedule.run_count),
                    schedule.queued_for,
                    schedule.anchor_at,
                    schedule.last_run_at,
                    schedule.created_at,
                    schedule.updated_at,
                ],
            )
            .map_err(|e| db_err("Failed to upsert workbench schedule", e))?;
            Ok(())
        })
    }

    pub fn get_schedule(&self, id: &str) -> AppResult<Option<WorkbenchSchedule>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!("SELECT {SCHEDULE_COLUMNS} FROM workbench_schedules WHERE id = ?1"),
                [id],
                map_schedule,
            )
            .optional()
            .map_err(|e| db_err("Failed to load workbench schedule", e))
        })
    }

    /// 全部定时（按建立时间）。
    pub fn list_schedules(&self) -> AppResult<Vec<WorkbenchSchedule>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {SCHEDULE_COLUMNS} FROM workbench_schedules ORDER BY created_at, id"
                ))
                .map_err(|e| db_err("Failed to prepare workbench schedules", e))?;
            let rows = stmt
                .query_map([], map_schedule)
                .map_err(|e| db_err("Failed to list workbench schedules", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench schedule row", e))
        })
    }

    pub fn delete_schedule(&self, id: &str) -> AppResult<bool> {
        self.db.write(|conn| {
            conn.execute(
                "DELETE FROM workbench_schedule_runs WHERE schedule_id = ?1",
                [id],
            )
            .map_err(|e| db_err("Failed to delete workbench schedule runs", e))?;
            let removed = conn
                .execute("DELETE FROM workbench_schedules WHERE id = ?1", [id])
                .map_err(|e| db_err("Failed to delete workbench schedule", e))?;
            Ok(removed > 0)
        })
    }

    /// 合并任务时定时跟着走。
    pub fn move_schedules(&self, from_task: &str, into_task: &str) -> AppResult<()> {
        self.db.write(|conn| {
            for table in ["workbench_schedules", "workbench_schedule_runs"] {
                conn.execute(
                    &format!("UPDATE {table} SET task_id = ?2 WHERE task_id = ?1"),
                    params![from_task, into_task],
                )
                .map_err(|e| db_err("Failed to move workbench schedules", e))?;
            }
            Ok(())
        })
    }

    pub fn upsert_schedule_run(&self, run: &WorkbenchScheduleRun) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO workbench_schedule_runs ({RUN_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT(id) DO UPDATE SET
                        status = excluded.status,
                        action = excluded.action,
                        session_id = excluded.session_id,
                        detail = excluded.detail"
                ),
                params![
                    run.id,
                    run.schedule_id,
                    run.task_id,
                    run.scheduled_for,
                    run.fired_at,
                    run.status,
                    run.action,
                    run.session_id,
                    run.detail,
                    run.trigger,
                ],
            )
            .map_err(|e| db_err("Failed to record workbench schedule run", e))?;
            conn.execute(
                "DELETE FROM workbench_schedule_runs WHERE schedule_id = ?1 AND id NOT IN (
                    SELECT id FROM workbench_schedule_runs WHERE schedule_id = ?1
                    ORDER BY fired_at DESC, rowid DESC LIMIT ?2
                 )",
                params![run.schedule_id, MAX_RUNS_PER_SCHEDULE],
            )
            .map_err(|e| db_err("Failed to trim workbench schedule runs", e))?;
            Ok(())
        })
    }

    pub fn get_schedule_run(&self, id: &str) -> AppResult<Option<WorkbenchScheduleRun>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!("SELECT {RUN_COLUMNS} FROM workbench_schedule_runs WHERE id = ?1"),
                [id],
                map_run,
            )
            .optional()
            .map_err(|e| db_err("Failed to load workbench schedule run", e))
        })
    }

    /// 全部运行记录，新的在前。
    pub fn list_schedule_runs(&self) -> AppResult<Vec<WorkbenchScheduleRun>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM workbench_schedule_runs
                     ORDER BY fired_at DESC, rowid DESC"
                ))
                .map_err(|e| db_err("Failed to prepare workbench schedule runs", e))?;
            let rows = stmt
                .query_map([], map_run)
                .map_err(|e| db_err("Failed to list workbench schedule runs", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench schedule run row", e))
        })
    }
}
