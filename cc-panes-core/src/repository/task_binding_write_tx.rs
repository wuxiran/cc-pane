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
//! closure runs once and is never replayed. `BEGIN` waits in the connection's
//! `busy_timeout` (5 s, set by `Database::new`) and is not retried, so the worst
//! case stall is the same single 5 s a plain write had before S3. A writer still
//! blocked after that gets the busy error back and nothing was written.
use super::TaskBindingRepository;
use crate::models::task_binding::{TaskBinding, TaskBindingStatus, UpdateTaskBindingRequest};
use crate::repository::DbWrite;
use crate::utils::AppResult;
use rusqlite::TransactionBehavior;

/// Repository operations bound to an open write transaction.
pub(crate) struct BindingTx<'c> {
    conn: &'c DbWrite<'c>,
}

/// The row a caller decided on: a conditional update only applies while the
/// binding is still that attempt (same session, same report revision and, when
/// given, the same status).
pub(crate) struct RowExpectation<'a> {
    pub session_id: Option<&'a str>,
    pub report_revision: i64,
    pub status: Option<&'a TaskBindingStatus>,
}

impl<'c> BindingTx<'c> {
    /// The transaction's handle, for a conditional write on another table of
    /// the same database that must commit or roll back with this one (S4).
    pub(crate) fn handle(&self) -> &DbWrite<'c> {
        self.conn
    }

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

    pub(crate) fn find_workers_of(&self, parent_id: &str) -> AppResult<Vec<TaskBinding>> {
        Ok(TaskBindingRepository::find_workers_of_on(
            self.conn, parent_id,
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
            None,
        )?)
    }

    /// Update only while the row still matches `expected`; `false` when it moved on.
    pub(crate) fn update_if_unchanged(
        &self,
        id: &str,
        expected: &RowExpectation<'_>,
        req: &UpdateTaskBindingRequest,
    ) -> AppResult<bool> {
        Ok(TaskBindingRepository::update_on(
            self.conn,
            id,
            req,
            false,
            Some(expected),
        )?)
    }

    pub(crate) fn delete(&self, id: &str) -> AppResult<bool> {
        Ok(TaskBindingRepository::delete_on(self.conn, id)?)
    }

    pub(crate) fn delete_cascade(&self, id: &str) -> AppResult<Vec<String>> {
        Ok(TaskBindingRepository::delete_cascade_on(self.conn, id)?)
    }
}

impl TaskBindingRepository {
    /// Run `work` in one `BEGIN IMMEDIATE` transaction and commit if it returns `Ok`.
    /// An `Err` rolls everything back. `work` must only use the [`BindingTx`]: the
    /// connection mutex is held, so calling back into the repository would deadlock
    /// (on a follower: fail with `DB_FOLLOWER_REENTRANT`). No file, process or
    /// notification side effects inside `work`: publish after the commit.
    pub(crate) fn write_tx<T>(
        &self,
        work: impl FnOnce(&BindingTx<'_>) -> AppResult<T>,
    ) -> AppResult<T> {
        // Desktop: `BEGIN IMMEDIATE` on the connection, as before. Follower: one
        // `follower_write_tx` (also `BEGIN IMMEDIATE`, window re-checked inside).
        self.writer
            .write_tx(&self.db, TransactionBehavior::Immediate, |tx| {
                work(&BindingTx { conn: tx })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::Database;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn repo_with_worker() -> TaskBindingRepository {
        let repo = TaskBindingRepository::new(Arc::new(Database::new_in_memory().unwrap()));
        let binding: TaskBinding = serde_json::from_value(serde_json::json!({
            "id": "worker", "title": "Worker", "role": "worker", "projectPath": "D:/repo",
            "cliTool": "codex", "status": "running", "progress": 0, "sortOrder": 0,
            "sessionId": "s1", "reportRevision": 3, "createdAt": "t", "updatedAt": "t"
        }))
        .unwrap();
        repo.insert(&binding).unwrap();
        repo
    }

    #[test]
    fn update_if_unchanged_requires_the_same_session_revision_and_status() {
        let repo = repo_with_worker();
        let waiting = UpdateTaskBindingRequest {
            status: Some(TaskBindingStatus::Waiting),
            ..Default::default()
        };
        let running = TaskBindingStatus::Running;
        let completed = TaskBindingStatus::Completed;
        let expect = |session_id, report_revision, status| RowExpectation {
            session_id,
            report_revision,
            status,
        };
        // Each predicate on its own must reject a row that moved on.
        for stale in [
            expect(Some("s2"), 3, Some(&running)),
            expect(None, 3, Some(&running)),
            expect(Some("s1"), 2, Some(&running)),
            expect(Some("s1"), 3, Some(&completed)),
        ] {
            assert!(!repo
                .write_tx(|tx| tx.update_if_unchanged("worker", &stale, &waiting))
                .unwrap());
        }
        let row = repo.get("worker").unwrap().unwrap();
        assert_eq!(row.status, TaskBindingStatus::Running);
        assert_eq!(row.updated_at, "t");
        assert!(repo
            .write_tx(|tx| tx.update_if_unchanged("worker", &expect(Some("s1"), 3, None), &waiting))
            .unwrap());
        assert_eq!(
            repo.get("worker").unwrap().unwrap().status,
            TaskBindingStatus::Waiting
        );
    }

    #[test]
    fn busy_begin_waits_one_busy_timeout_without_retries_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let db = Database::new(path.clone()).unwrap();
        let timeout = Duration::from_millis(300);
        db.connection().unwrap().busy_timeout(timeout).unwrap();
        let db = Arc::new(db);
        let repo = TaskBindingRepository::new(db.clone());
        let blocker = rusqlite::Connection::open(&path).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut ran = false;
        let started = Instant::now();
        let error = repo
            .write_tx(|_| {
                ran = true;
                Ok(())
            })
            .unwrap_err();
        // A loaded runner can deschedule us for longer than the busy timeout.
        // Verify that SQLite waited, then count attempts directly below.
        assert!(started.elapsed() >= timeout, "lock wait returned early");
        assert!(!ran);
        assert!(error.to_string().contains("locked"), "{error}");
        // SQLite restarts the callback count at zero for each new BEGIN.
        // Permit one internal retry, then refuse. Any repository-level retry
        // would add another [0, 1] pair. The connection is synchronous.
        thread_local! {
            static BUSY_CALLS: std::cell::RefCell<Vec<i32>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        db.connection()
            .unwrap()
            .busy_handler(Some(|count| {
                BUSY_CALLS.with(|calls| calls.borrow_mut().push(count));
                count == 0
            }))
            .unwrap();
        let error = repo
            .write_tx::<()>(|_| panic!("busy transaction ran"))
            .unwrap_err();
        assert!(error.to_string().contains("locked"), "{error}");
        BUSY_CALLS.with(|calls| assert_eq!(calls.take(), [0, 1]));
        blocker.execute_batch("COMMIT").unwrap();
        repo.write_tx(|_| Ok(())).unwrap();
    }
}
