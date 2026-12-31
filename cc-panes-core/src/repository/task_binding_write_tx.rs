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

    /// The verdict and report revision must commit together. Later metadata edits
    /// cannot replace the immutable verdict or reattach it to another revision.
    pub(crate) fn bind_review(
        &self,
        binding: &TaskBinding,
        review: &serde_json::Value,
    ) -> AppResult<()> {
        let valid = |value: &str| {
            matches!(value.len(), 40 | 64) && value.bytes().all(|c| c.is_ascii_hexdigit())
        };
        let head = review["head"].as_str().unwrap_or_default();
        let tree = review["tree"].as_str().unwrap_or_default();
        let verdict = review["verdict"].as_str().unwrap_or_default();
        if binding.worker_kind.as_deref() != Some("reviewer")
            || binding.status != TaskBindingStatus::Completed
            || binding.session_id.is_none()
            || binding.session_id.as_deref() != review["sessionId"].as_str()
            || !valid(head)
            || !valid(tree)
            || head.len() != tree.len()
            || !matches!(verdict, "approve" | "reject")
        {
            return Err("codeReview requires a completed reviewer, full head/tree IDs and approve or reject".into());
        }
        let n = self.conn.execute(
            "INSERT INTO code_reviews(binding_id,revision,session_id,commit_id,tree_id,verdict)
            VALUES (?1,?2,?3,?4,?5,?6)
            ON CONFLICT(binding_id,revision) DO UPDATE SET verdict=excluded.verdict
            WHERE session_id=excluded.session_id AND commit_id=excluded.commit_id
              AND tree_id=excluded.tree_id AND verdict=excluded.verdict",
            rusqlite::params![
                binding.id,
                binding.report_revision,
                binding.session_id,
                head,
                tree,
                verdict
            ],
        )?;
        if n == 0 {
            return Err("this report revision already has a different review".into());
        }
        Ok(())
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
#[path = "task_binding_write_tx_tests.rs"]
mod tests;
