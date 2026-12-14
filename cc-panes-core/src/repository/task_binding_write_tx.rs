//! Cross-process safe read-modify-write for `task_bindings` (docs/123 S3).
//!
//! The desktop and cc-panes-web each open their own connection to `data.db`, so a
//! process-local lock cannot keep "read the old row, then write the new one" atomic.
//! [`TaskBindingRepository::write_tx`] runs the whole read-modify-write inside one
//! `BEGIN IMMEDIATE` transaction: the write lock is taken before the first read, so
//! a second writer in any process waits until this one commits and then reads the
//! committed row.
//!
//! `SQLITE_BUSY`: with `BEGIN IMMEDIATE` (and WAL), contention can only surface at
//! `BEGIN`; statements inside the transaction already hold the write lock, so the
//! closure runs once and is never replayed. `BEGIN` first waits in the connection's
//! `busy_timeout` (5 s, set by `Database::new`), then is retried
//! [`BEGIN_RETRIES`] more times after a short backoff. A writer that is still
//! blocked after that gets the busy error back and nothing was written.
use super::TaskBindingRepository;
use crate::models::task_binding::{TaskBinding, TaskBindingStatus, UpdateTaskBindingRequest};
use crate::utils::{AppError, AppResult};
use rusqlite::{Connection, ErrorCode, TransactionBehavior};
use std::time::Duration;
use tracing::warn;

/// Extra `BEGIN IMMEDIATE` attempts after the first one exhausts `busy_timeout`.
const BEGIN_RETRIES: u32 = 2;
const BEGIN_BACKOFF: Duration = Duration::from_millis(50);

/// Repository operations bound to an open write transaction.
pub(crate) struct BindingTx<'c> {
    conn: &'c Connection,
}

impl BindingTx<'_> {
    pub(crate) fn get(&self, id: &str) -> AppResult<Option<TaskBinding>> {
        Ok(TaskBindingRepository::get_on(self.conn, id)?)
    }

    pub(crate) fn find_by_session_id(&self, session_id: &str) -> AppResult<Option<TaskBinding>> {
        Ok(TaskBindingRepository::find_by_session_id_on(
            self.conn, session_id,
        )?)
    }

    pub(crate) fn find_leader_by_plan(
        &self,
        normalized_plan_path: &str,
        project_path: Option<&str>,
    ) -> AppResult<Option<TaskBinding>> {
        Ok(TaskBindingRepository::find_leader_by_plan_on(
            self.conn,
            normalized_plan_path,
            project_path,
        )?)
    }

    pub(crate) fn find_worker_for_registration(
        &self,
        parent_id: &str,
        session_id: &str,
        resume_id: Option<&str>,
    ) -> AppResult<Option<TaskBinding>> {
        Ok(TaskBindingRepository::find_worker_for_registration_on(
            self.conn, parent_id, session_id, resume_id,
        )?)
    }

    pub(crate) fn insert(&self, binding: &TaskBinding) -> AppResult<()> {
        Ok(TaskBindingRepository::insert_on(self.conn, binding)?)
    }

    pub(crate) fn update_with_result_reset(
        &self,
        id: &str,
        req: &UpdateTaskBindingRequest,
        reset_result: bool,
    ) -> AppResult<bool> {
        Ok(TaskBindingRepository::update_on(
            self.conn,
            id,
            req,
            reset_result,
            None::<&TaskBindingStatus>,
        )?)
    }
}

impl TaskBindingRepository {
    /// Run `work` in one `BEGIN IMMEDIATE` transaction and commit if it returns `Ok`.
    /// An `Err` rolls everything back. `work` must only use the [`BindingTx`]: the
    /// connection mutex is held, so calling back into the repository would deadlock.
    pub(crate) fn write_tx<T>(
        &self,
        work: impl FnOnce(&BindingTx<'_>) -> AppResult<T>,
    ) -> AppResult<T> {
        let mut conn = self.db.connection()?;
        let mut attempt = 0;
        let tx = loop {
            match conn.transaction_with_behavior(TransactionBehavior::Immediate) {
                Ok(tx) => break tx,
                Err(error) if is_busy(&error) && attempt < BEGIN_RETRIES => {
                    attempt += 1;
                    warn!(attempt, %error, "task_bindings write lock busy; retrying");
                    std::thread::sleep(BEGIN_BACKOFF * attempt);
                }
                Err(error) => return Err(AppError::from(error)),
            }
        };
        let out = work(&BindingTx { conn: &tx })?;
        tx.commit()?;
        Ok(out)
    }
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::Database;
    use std::sync::Arc;

    #[test]
    fn update_if_status_skips_a_row_whose_status_moved_on() {
        let repo = TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap()));
        let binding: TaskBinding = serde_json::from_value(serde_json::json!({
            "id": "worker", "title": "Worker", "role": "worker", "projectPath": "D:/repo",
            "cliTool": "codex", "status": "completed", "progress": 100, "sortOrder": 0,
            "completionSummary": "done", "createdAt": "t", "updatedAt": "t"
        }))
        .unwrap();
        repo.insert(&binding).unwrap();
        let waiting = UpdateTaskBindingRequest {
            status: Some(TaskBindingStatus::Waiting),
            ..Default::default()
        };
        assert!(!repo
            .update_if_status("worker", &TaskBindingStatus::Running, &waiting)
            .unwrap());
        let row = repo.get("worker").unwrap().unwrap();
        assert_eq!(row.status, TaskBindingStatus::Completed);
        assert_eq!(row.updated_at, "t");
        assert!(repo
            .update_if_status("worker", &TaskBindingStatus::Completed, &waiting)
            .unwrap());
        assert_eq!(
            repo.get("worker").unwrap().unwrap().status,
            TaskBindingStatus::Waiting
        );
    }

    #[test]
    fn begin_gives_up_with_busy_after_bounded_retries_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let db = Database::new(path.clone()).unwrap();
        db.connection()
            .unwrap()
            .busy_timeout(Duration::from_millis(20))
            .unwrap();
        let repo = TaskBindingRepository::new(Arc::new(db));
        let blocker = Connection::open(&path).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut ran = false;
        let error = repo
            .write_tx(|_| {
                ran = true;
                Ok(())
            })
            .unwrap_err();
        assert!(!ran);
        assert!(error.to_string().contains("locked"), "{error}");
        blocker.execute_batch("COMMIT").unwrap();
        repo.write_tx(|_| Ok(())).unwrap();
    }
}
