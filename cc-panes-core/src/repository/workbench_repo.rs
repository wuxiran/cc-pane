//! 工作台仓库（docs/118 §3）：`workbench_tasks` / `workbench_task_sessions` /
//! `workbench_task_events` / `workbench_digests` / `workbench_task_links` 五张表的读写。
//!
//! 只做 SQL；归属、切段、状态推导等规则在 `services::workbench`。
use crate::models::workbench::{
    TaskSplit, WorkbenchDigest, WorkbenchEvent, WorkbenchLifecycle, WorkbenchLinkKind,
    WorkbenchSessionRole, WorkbenchTask, WorkbenchTaskLink, WorkbenchTaskSession,
};
use crate::repository::Database;
use crate::utils::{AppError, AppResult};
use rusqlite::TransactionBehavior;
use rusqlite::{params, OptionalExtension, Row};
use std::sync::Arc;

/// 每个任务在库里最多留多少条脉络节点（契约只返回最近 20 条，留余量给「更早」计数）。
pub const MAX_EVENTS_PER_TASK: i64 = 60;

const TASK_COLUMNS: &str = "id, title, title_locked, title_placeholder, goal, project_path,
    workspace_name, lifecycle, snooze_until, todo_id, parent_id, follows_id, split_json, origin,
    pending_cli, created_at, updated_at, last_touched_at, done_at";

const SESSION_COLUMNS: &str = "task_id, session_id, cli_tool, role, binding_id, resume_id,
    transcript_path, joined_at, ended_at, exit_code, last_seen_at, last_turn_end_at, needs_since,
    range_from, range_to, turns, first_prompt, last_prompt";

fn db_err(context: &str, error: rusqlite::Error) -> AppError {
    AppError::from(format!("{context}: {error}"))
}

fn map_task(row: &Row<'_>) -> rusqlite::Result<WorkbenchTask> {
    let split_json: Option<String> = row.get(12)?;
    Ok(WorkbenchTask {
        id: row.get(0)?,
        title: row.get(1)?,
        title_locked: row.get::<_, i64>(2)? != 0,
        title_placeholder: row.get::<_, i64>(3)? != 0,
        goal: row.get(4)?,
        project_path: row.get(5)?,
        workspace_name: row.get(6)?,
        lifecycle: WorkbenchLifecycle::parse(&row.get::<_, String>(7)?),
        snooze_until: row.get(8)?,
        todo_id: row.get(9)?,
        parent_id: row.get(10)?,
        follows_id: row.get(11)?,
        split: split_json.and_then(|raw| serde_json::from_str::<TaskSplit>(&raw).ok()),
        origin: row.get(13)?,
        pending_cli: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        last_touched_at: row.get(17)?,
        done_at: row.get(18)?,
    })
}

fn map_session(row: &Row<'_>) -> rusqlite::Result<WorkbenchTaskSession> {
    Ok(WorkbenchTaskSession {
        task_id: row.get(0)?,
        session_id: row.get(1)?,
        cli_tool: row.get(2)?,
        role: WorkbenchSessionRole::parse(&row.get::<_, String>(3)?),
        binding_id: row.get(4)?,
        resume_id: row.get(5)?,
        transcript_path: row.get(6)?,
        joined_at: row.get(7)?,
        ended_at: row.get(8)?,
        exit_code: row.get(9)?,
        last_seen_at: row.get(10)?,
        last_turn_end_at: row.get(11)?,
        needs_since: row.get(12)?,
        range_from: row.get(13)?,
        range_to: row.get(14)?,
        turns: row.get(15)?,
        first_prompt: row.get(16)?,
        last_prompt: row.get(17)?,
    })
}

const LINK_COLUMNS: &str = "id, from_task, to_task, kind, created_at, created_by";

/// V55 之前的库（daemon follower 窗口下限是 V54）没有连线表：读当作空，删顺带跳过。
const LINKS_TABLE_EXISTS: &str =
    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'workbench_task_links'";

fn map_link(row: &Row<'_>) -> rusqlite::Result<Option<WorkbenchTaskLink>> {
    let kind: String = row.get(3)?;
    let Some(kind) = WorkbenchLinkKind::parse(&kind) else {
        return Ok(None);
    };
    Ok(Some(WorkbenchTaskLink {
        id: row.get(0)?,
        from: row.get(1)?,
        to: row.get(2)?,
        kind,
        created_at: row.get(4)?,
        created_by: row.get(5)?,
    }))
}

fn map_event(row: &Row<'_>) -> rusqlite::Result<WorkbenchEvent> {
    Ok(WorkbenchEvent {
        id: row.get(0)?,
        task_id: row.get(1)?,
        at: row.get(2)?,
        kind: row.get(3)?,
        text: row.get(4)?,
        by: row.get(5)?,
        code: row.get(6)?,
        session_id: row.get(7)?,
    })
}

fn map_digest(row: &Row<'_>) -> rusqlite::Result<WorkbenchDigest> {
    Ok(WorkbenchDigest {
        task_id: row.get(0)?,
        session_id: row.get(1)?,
        source: row.get(2)?,
        goal: row.get(3)?,
        done: row.get(4)?,
        stopped_at: row.get(5)?,
        needs_you: row.get(6)?,
        next_step: row.get(7)?,
        suggest_done: row.get::<_, i64>(8)? != 0,
        generated_at: row.get(9)?,
        input_cursor: row.get(10)?,
    })
}

#[path = "workbench_schedule_repo.rs"]
mod schedules;

pub struct WorkbenchRepository {
    db: Arc<Database>,
}

impl WorkbenchRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self { db }
    }

    // ============ tasks ============

    pub fn upsert_task(&self, task: &WorkbenchTask) -> AppResult<()> {
        self.db.write(|conn| {
            let split_json = task
                .split
                .as_ref()
                .and_then(|split| serde_json::to_string(split).ok());
            conn.execute(
                &format!(
                    "INSERT INTO workbench_tasks ({TASK_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                     ON CONFLICT(id) DO UPDATE SET
                        title = excluded.title,
                        title_locked = excluded.title_locked,
                        title_placeholder = excluded.title_placeholder,
                        goal = excluded.goal,
                        project_path = excluded.project_path,
                        workspace_name = excluded.workspace_name,
                        lifecycle = excluded.lifecycle,
                        snooze_until = excluded.snooze_until,
                        todo_id = excluded.todo_id,
                        parent_id = excluded.parent_id,
                        follows_id = excluded.follows_id,
                        split_json = excluded.split_json,
                        origin = excluded.origin,
                        pending_cli = excluded.pending_cli,
                        updated_at = excluded.updated_at,
                        last_touched_at = excluded.last_touched_at,
                        done_at = excluded.done_at"
                ),
                params![
                    task.id,
                    task.title,
                    task.title_locked as i64,
                    task.title_placeholder as i64,
                    task.goal,
                    task.project_path,
                    task.workspace_name,
                    task.lifecycle.as_str(),
                    task.snooze_until,
                    task.todo_id,
                    task.parent_id,
                    task.follows_id,
                    split_json,
                    task.origin,
                    task.pending_cli,
                    task.created_at,
                    task.updated_at,
                    task.last_touched_at,
                    task.done_at,
                ],
            )
            .map_err(|e| db_err("Failed to upsert workbench task", e))?;
            Ok(())
        })
    }

    pub fn get_task(&self, id: &str) -> AppResult<Option<WorkbenchTask>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!("SELECT {TASK_COLUMNS} FROM workbench_tasks WHERE id = ?1"),
                [id],
                map_task,
            )
            .optional()
            .map_err(|e| db_err("Failed to load workbench task", e))
        })
    }

    /// 全部任务（含已归档），按创建时间排序。任务量是「人手里的事」量级，全量读即可。
    pub fn list_tasks(&self, include_archived: bool) -> AppResult<Vec<WorkbenchTask>> {
        self.db.read(|conn| {
            let sql = if include_archived {
                format!("SELECT {TASK_COLUMNS} FROM workbench_tasks ORDER BY created_at, id")
            } else {
                format!(
                    "SELECT {TASK_COLUMNS} FROM workbench_tasks
                     WHERE lifecycle != 'archived' ORDER BY created_at, id"
                )
            };
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| db_err("Failed to prepare workbench task list", e))?;
            let rows = stmt
                .query_map([], map_task)
                .map_err(|e| db_err("Failed to list workbench tasks", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench task row", e))
        })
    }

    pub fn delete_task(&self, id: &str) -> AppResult<bool> {
        self.db.write_tx(TransactionBehavior::Deferred, |tx| {
            for table in [
                "workbench_task_sessions",
                "workbench_task_events",
                "workbench_digests",
                "workbench_schedules",
                "workbench_schedule_runs",
            ] {
                tx.execute(&format!("DELETE FROM {table} WHERE task_id = ?1"), [id])
                    .map_err(|e| db_err("Failed to delete workbench task children", e))?;
            }
            let has_links: i64 = tx
                .query_row(LINKS_TABLE_EXISTS, [], |row| row.get(0))
                .map_err(|e| db_err("Failed to check workbench links table", e))?;
            if has_links > 0 {
                tx.execute(
                    "DELETE FROM workbench_task_links WHERE from_task = ?1 OR to_task = ?1",
                    [id],
                )
                .map_err(|e| db_err("Failed to delete workbench task links", e))?;
            }
            tx.execute(
                "UPDATE workbench_tasks SET parent_id = NULL WHERE parent_id = ?1",
                [id],
            )
            .map_err(|e| db_err("Failed to detach workbench children", e))?;
            tx.execute(
                "UPDATE workbench_tasks SET follows_id = NULL WHERE follows_id = ?1",
                [id],
            )
            .map_err(|e| db_err("Failed to detach workbench followers", e))?;
            let removed = tx
                .execute("DELETE FROM workbench_tasks WHERE id = ?1", [id])
                .map_err(|e| db_err("Failed to delete workbench task", e))?;
            Ok(removed > 0)
        })
    }

    // ============ sessions ============

    pub fn upsert_session(&self, session: &WorkbenchTaskSession) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO workbench_task_sessions ({SESSION_COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
                     ON CONFLICT(task_id, session_id, range_from) DO UPDATE SET
                        cli_tool = excluded.cli_tool,
                        role = excluded.role,
                        binding_id = excluded.binding_id,
                        resume_id = excluded.resume_id,
                        transcript_path = excluded.transcript_path,
                        ended_at = excluded.ended_at,
                        exit_code = excluded.exit_code,
                        last_seen_at = excluded.last_seen_at,
                        last_turn_end_at = excluded.last_turn_end_at,
                        needs_since = excluded.needs_since,
                        range_to = excluded.range_to,
                        turns = excluded.turns,
                        first_prompt = excluded.first_prompt,
                        last_prompt = excluded.last_prompt"
                ),
                params![
                    session.task_id,
                    session.session_id,
                    session.cli_tool,
                    session.role.as_str(),
                    session.binding_id,
                    session.resume_id,
                    session.transcript_path,
                    session.joined_at,
                    session.ended_at,
                    session.exit_code,
                    session.last_seen_at,
                    session.last_turn_end_at,
                    session.needs_since,
                    session.range_from,
                    session.range_to,
                    session.turns,
                    session.first_prompt,
                    session.last_prompt,
                ],
            )
            .map_err(|e| db_err("Failed to upsert workbench session", e))?;
            Ok(())
        })
    }

    /// 会话当前所在的那一段（`range_to IS NULL`）。理论上最多一行；多于一行时取最新加入的。
    pub fn current_segment(&self, session_id: &str) -> AppResult<Option<WorkbenchTaskSession>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!(
                    "SELECT {SESSION_COLUMNS} FROM workbench_task_sessions
                     WHERE session_id = ?1 AND range_to IS NULL
                     ORDER BY joined_at DESC LIMIT 1"
                ),
                [session_id],
                map_session,
            )
            .optional()
            .map_err(|e| db_err("Failed to load workbench session segment", e))
        })
    }

    /// 会话最近的一段（不论是否已定格），切段时用它接续。
    pub fn latest_segment(&self, session_id: &str) -> AppResult<Option<WorkbenchTaskSession>> {
        self.db.read(|conn| {
            conn.query_row(
                &format!(
                    "SELECT {SESSION_COLUMNS} FROM workbench_task_sessions
                     WHERE session_id = ?1 ORDER BY range_from DESC, joined_at DESC LIMIT 1"
                ),
                [session_id],
                map_session,
            )
            .optional()
            .map_err(|e| db_err("Failed to load latest workbench session segment", e))
        })
    }

    pub fn list_sessions(&self) -> AppResult<Vec<WorkbenchTaskSession>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {SESSION_COLUMNS} FROM workbench_task_sessions ORDER BY joined_at, range_from"
                ))
                .map_err(|e| db_err("Failed to prepare workbench session list", e))?;
            let rows = stmt
                .query_map([], map_session)
                .map_err(|e| db_err("Failed to list workbench sessions", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench session row", e))
        })
    }

    pub fn sessions_of_task(&self, task_id: &str) -> AppResult<Vec<WorkbenchTaskSession>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {SESSION_COLUMNS} FROM workbench_task_sessions
                     WHERE task_id = ?1 ORDER BY joined_at, range_from"
                ))
                .map_err(|e| db_err("Failed to prepare workbench task sessions", e))?;
            let rows = stmt
                .query_map([task_id], map_session)
                .map_err(|e| db_err("Failed to list workbench task sessions", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench task session row", e))
        })
    }

    /// 把一个任务的全部会话段改挂到另一个任务（合并回去）。
    pub fn move_sessions(&self, from_task: &str, into_task: &str) -> AppResult<usize> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE OR REPLACE workbench_task_sessions SET task_id = ?2 WHERE task_id = ?1",
                params![from_task, into_task],
            )
            .map_err(|e| db_err("Failed to move workbench sessions", e))
        })
    }

    /// 同一任务里同一会话的相邻两段（`a.range_to == b.range_from`）拼回一段。
    pub fn delete_segment(
        &self,
        task_id: &str,
        session_id: &str,
        range_from: i64,
    ) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                "DELETE FROM workbench_task_sessions WHERE task_id = ?1 AND session_id = ?2 AND range_from = ?3",
                params![task_id, session_id, range_from],
            )
            .map_err(|e| db_err("Failed to delete workbench session segment", e))?;
            Ok(())
        })
    }

    /// 标记会话看过：更新它所有段（看过就是看过，与切段无关）。
    pub fn set_last_seen(&self, session_id: &str, at: &str) -> AppResult<usize> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE workbench_task_sessions SET last_seen_at = ?2 WHERE session_id = ?1",
                params![session_id, at],
            )
            .map_err(|e| db_err("Failed to mark workbench session seen", e))
        })
    }

    // ============ events ============

    pub fn add_event(&self, event: &WorkbenchEvent) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                "INSERT INTO workbench_task_events (task_id, at, kind, text, by_source, code, session_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    event.task_id,
                    event.at,
                    event.kind,
                    event.text,
                    event.by,
                    event.code,
                    event.session_id,
                ],
            )
            .map_err(|e| db_err("Failed to add workbench event", e))?;
            conn.execute(
                "DELETE FROM workbench_task_events WHERE task_id = ?1 AND id NOT IN (
                    SELECT id FROM workbench_task_events WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2
                 )",
                params![event.task_id, MAX_EVENTS_PER_TASK],
            )
            .map_err(|e| db_err("Failed to trim workbench events", e))?;
            Ok(())
        })
    }

    /// 任务里最近一条用户说的话（判断 hook 上报的 prompt 是不是面板刚记过的同一句）。
    pub fn latest_user_event(&self, task_id: &str) -> AppResult<Option<WorkbenchEvent>> {
        self.db.read(|conn| {
            conn.query_row(
                "SELECT id, task_id, at, kind, text, by_source, code, session_id
                 FROM workbench_task_events WHERE task_id = ?1 AND by_source = 'user'
                 ORDER BY id DESC LIMIT 1",
                params![task_id],
                map_event,
            )
            .optional()
            .map_err(|e| db_err("Failed to read latest workbench user event", e))
        })
    }

    /// 全部节点（按任务分组前的原始列表，时间正序）。
    pub fn list_events(&self) -> AppResult<Vec<WorkbenchEvent>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, task_id, at, kind, text, by_source, code, session_id
                     FROM workbench_task_events ORDER BY id",
                )
                .map_err(|e| db_err("Failed to prepare workbench events", e))?;
            let rows = stmt
                .query_map([], map_event)
                .map_err(|e| db_err("Failed to list workbench events", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench event row", e))
        })
    }

    pub fn move_events(&self, from_task: &str, into_task: &str) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                "UPDATE workbench_task_events SET task_id = ?2 WHERE task_id = ?1",
                params![from_task, into_task],
            )
            .map_err(|e| db_err("Failed to move workbench events", e))?;
            Ok(())
        })
    }

    // ============ digests ============

    pub fn upsert_digest(&self, digest: &WorkbenchDigest) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                "INSERT INTO workbench_digests (task_id, session_id, source, goal, done, stopped_at,
                    needs_you, next_step, suggest_done, generated_at, input_cursor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(task_id, session_id) DO UPDATE SET
                    source = excluded.source,
                    goal = excluded.goal,
                    done = excluded.done,
                    stopped_at = excluded.stopped_at,
                    needs_you = excluded.needs_you,
                    next_step = excluded.next_step,
                    suggest_done = excluded.suggest_done,
                    generated_at = excluded.generated_at,
                    input_cursor = excluded.input_cursor",
                params![
                    digest.task_id,
                    digest.session_id,
                    digest.source,
                    digest.goal,
                    digest.done,
                    digest.stopped_at,
                    digest.needs_you,
                    digest.next_step,
                    digest.suggest_done as i64,
                    digest.generated_at,
                    digest.input_cursor,
                ],
            )
            .map_err(|e| db_err("Failed to upsert workbench digest", e))?;
            Ok(())
        })
    }

    pub fn list_digests(&self) -> AppResult<Vec<WorkbenchDigest>> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT task_id, session_id, source, goal, done, stopped_at, needs_you, next_step,
                            suggest_done, generated_at, input_cursor
                     FROM workbench_digests ORDER BY generated_at",
                )
                .map_err(|e| db_err("Failed to prepare workbench digests", e))?;
            let rows = stmt
                .query_map([], map_digest)
                .map_err(|e| db_err("Failed to list workbench digests", e))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| db_err("Failed to read workbench digest row", e))
        })
    }

    pub fn delete_digests_of_task(&self, task_id: &str) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                "DELETE FROM workbench_digests WHERE task_id = ?1",
                [task_id],
            )
            .map_err(|e| db_err("Failed to delete workbench digests", e))?;
            Ok(())
        })
    }

    // ============ links ============

    /// 全部手动连线（流程 / 关联），按创建时间排序。没有连线表的旧库返回空。
    pub fn list_links(&self) -> AppResult<Vec<WorkbenchTaskLink>> {
        self.db.read(|conn| {
            let exists: i64 = conn
                .query_row(LINKS_TABLE_EXISTS, [], |row| row.get(0))
                .map_err(|e| db_err("Failed to check workbench links table", e))?;
            if exists == 0 {
                return Ok(Vec::new());
            }
            let rows = conn
                .query_rows(
                    &format!(
                        "SELECT {LINK_COLUMNS} FROM workbench_task_links ORDER BY created_at, id"
                    ),
                    [],
                    map_link,
                )
                .map_err(|e| db_err("Failed to list workbench links", e))?;
            Ok(rows.into_iter().flatten().collect())
        })
    }

    pub fn insert_link(&self, link: &WorkbenchTaskLink) -> AppResult<()> {
        self.db.write(|conn| {
            conn.execute(
                &format!(
                    "INSERT INTO workbench_task_links ({LINK_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
                ),
                params![
                    link.id,
                    link.from,
                    link.to,
                    link.kind.as_str(),
                    link.created_at,
                    link.created_by,
                ],
            )
            .map_err(|e| db_err("Failed to insert workbench link", e))?;
            Ok(())
        })
    }

    pub fn delete_link(&self, id: &str) -> AppResult<bool> {
        self.db.write(|conn| {
            let removed = conn
                .execute("DELETE FROM workbench_task_links WHERE id = ?1", [id])
                .map_err(|e| db_err("Failed to delete workbench link", e))?;
            Ok(removed > 0)
        })
    }
}
