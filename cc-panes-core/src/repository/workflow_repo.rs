//! Persistence for staged workflows (docs/114 §3).
//!
//! Approval columns are written only by [`WorkflowRepository::approve`] and task
//! claims only by [`WorkflowRepository::claim_task`] (compare-and-set), so a
//! concurrent progress save can never erase an approval or double-claim a task.
//!
//! Claim generation (docs/121 3.1b, V51): `claim_generation` grows by one on every
//! claim and renewal, and every settle compares it, so a holder whose claim was
//! released (and maybe re-claimed by another driver) can no longer touch the row.
//! `claimed_at` is the wall-clock time of the last claim or renewal and only feeds
//! the staleness decision. `receipt_binding_id` is written once, before any
//! session starts ([`WorkflowRepository::bind_receipt`]), so a known launch never
//! looks receiptless again. Claims and renewals only succeed while the workflow is
//! live and the task's stage running. [`WorkflowRepository::save_progress`] writes
//! only real reducer transitions, each conditional on the state the reducer
//! started from.
//!
//! Lease fencing (docs/123 §5.6, route B S4): the `*_fenced` variants take an
//! optional [`LeaseFence`] and, when one is given, AND [`lease_fence_clause`]
//! into the same statement, so a host that lost the orchestration lease can no
//! longer claim, renew, record a receipt or settle. `None` is today's statement.
//! [`WorkflowRepository::bind_receipt_fenced`] also records the launching host's
//! epoch and the receipt time (V54) in the same compare-and-set.

use super::Database;
use crate::models::orchestration_lease::{lease_fence_clause, LeaseFence};
use crate::models::workflow::*;
use crate::repository::{DbRead, DbWrite};
use rusqlite::TransactionBehavior;
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeMap;
use std::sync::Arc;

pub struct WorkflowRepository {
    db: Arc<Database>,
    pub(crate) writer: super::OrchestrationWriter,
}

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// [`WorkflowRepository::save_progress`] inside its transaction: a conflict rolls
/// back like an error but is reported as `Ok(false)`.
enum SaveError {
    Conflict,
    Failed(String),
}

impl SaveError {
    fn failed(error: impl std::fmt::Display) -> Self {
        Self::Failed(error.to_string())
    }
}

impl crate::repository::FromDbAccess for SaveError {
    fn from_db_access(error: crate::utils::error::AppError) -> Self {
        Self::Failed(error.to_string())
    }
}

fn parse<T: std::str::FromStr<Err = String>>(text: String) -> rusqlite::Result<T> {
    text.parse::<T>().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, error.into())
    })
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// A task currently `claimed`, with its claim generation and claim time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedTask {
    pub workflow_id: String,
    pub stage_index: u32,
    pub task_key: String,
    pub generation: i64,
    pub claimed_at: Option<String>,
    /// The child binding recorded before launch, if the launch got that far.
    pub receipt_binding_id: Option<String>,
    /// Lease epoch of the host that recorded the receipt (V54; `None` for unfenced
    /// launches and rows written before S4).
    pub launch_epoch: Option<i64>,
    /// When the receipt was recorded (V54).
    pub launch_started_at: Option<String>,
}

/// SQL condition for an optional fence bound at `?epoch_param` / `?owner_param`:
/// always true when the epoch parameter is NULL (unfenced), otherwise
/// [`lease_fence_clause`].
fn optional_fence(epoch_param: usize, owner_param: usize) -> String {
    format!(
        "(?{epoch_param} IS NULL OR {})",
        lease_fence_clause(epoch_param, owner_param)
    )
}

fn fence_params(fence: Option<&LeaseFence>) -> (Option<i64>, Option<&str>) {
    (
        fence.map(|fence| fence.epoch),
        fence.map(|fence| fence.owner_id.as_str()),
    )
}

/// SQL condition (params ?1 = workflow id, ?2 = stage index): the workflow is not
/// terminal and the stage is running, so a claim may be taken or kept.
const CLAIMABLE: &str = "EXISTS (SELECT 1 FROM workflows w
        WHERE w.id = ?1 AND w.status IN ('running', 'waiting_approval'))
    AND EXISTS (SELECT 1 FROM workflow_stages s
        WHERE s.workflow_id = ?1 AND s.stage_index = ?2 AND s.status = 'running')";

impl WorkflowRepository {
    pub fn new(db: Arc<Database>) -> Self {
        Self::with_writer(db, super::OrchestrationWriter::default())
    }

    pub fn with_writer(db: Arc<Database>, writer: super::OrchestrationWriter) -> Self {
        Self { db, writer }
    }

    /// Insert a new workflow with all stages and tasks in one transaction.
    pub fn insert(&self, workflow: &Workflow) -> Result<(), String> {
        self.writer
            .write_tx(&self.db, TransactionBehavior::Deferred, |tx| {
                let pools = serde_json::to_string(&workflow.pools).map_err(err)?;
                tx.execute(
                    "INSERT INTO workflows (id, pools_json, status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        workflow.id,
                        pools,
                        workflow.status.as_str(),
                        workflow.created_at,
                        workflow.updated_at
                    ],
                )
                .map_err(|error| match error {
                    rusqlite::Error::SqliteFailure(code, _)
                        if code.code == rusqlite::ErrorCode::ConstraintViolation =>
                    {
                        format!("workflow '{}' already exists", workflow.id)
                    }
                    other => other.to_string(),
                })?;
                for stage in &workflow.stages {
                    tx.execute(
                        "INSERT INTO workflow_stages (workflow_id, stage_index, stage_key, title,
                        requires_approval, status, approved_at, approved_via, error, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            workflow.id,
                            stage.index,
                            stage.key,
                            stage.title,
                            stage.requires_approval,
                            stage.status.as_str(),
                            stage.approved_at,
                            stage.approved_via,
                            stage.error,
                            workflow.updated_at
                        ],
                    )
                    .map_err(err)?;
                    for task in &stage.tasks {
                        insert_task(tx, &workflow.id, stage.index, task, &workflow.updated_at)?;
                    }
                }
                Ok(())
            })
    }

    pub fn get(&self, id: &str) -> Result<Option<Workflow>, String> {
        self.db.read(|conn| load(conn, id))
    }

    /// Workflows ordered by most recent update. `active_only` keeps non-terminal ones.
    pub fn list(&self, active_only: bool, limit: u32) -> Result<Vec<Workflow>, String> {
        self.db.read(|conn| {
            let sql = if active_only {
                "SELECT id FROM workflows WHERE status IN ('running', 'waiting_approval')
                 ORDER BY updated_at DESC LIMIT ?1"
            } else {
                "SELECT id FROM workflows ORDER BY updated_at DESC LIMIT ?1"
            };
            let ids: Vec<String> = conn
                .prepare(sql)
                .map_err(err)?
                .query_map(params![limit], |row| row.get(0))
                .map_err(err)?
                .collect::<Result<_, _>>()
                .map_err(err)?;
            let mut workflows = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(workflow) = load(conn, &id)? {
                    workflows.push(workflow);
                }
            }
            Ok(workflows)
        })
    }

    /// Persist the transitions from `before` (the snapshot the reducer started
    /// from) to `after`: statuses, errors, results and binding ids. Every changed
    /// row is written only if it still holds its `before` state; otherwise nothing
    /// is written and `Ok(false)` tells the caller to reload and reduce again.
    /// Never touches approval columns, unchanged rows or claims.
    pub fn save_progress(&self, before: &Workflow, after: &Workflow) -> Result<bool, String> {
        // A conflict must roll back the rows already written in this transaction,
        // so it travels as an error out of `write_tx` and becomes `Ok(false)` here.
        let saved = self.writer.write_tx(&self.db, TransactionBehavior::Deferred, |tx| {
            let at = now();
            let changed = tx
                .execute(
                    "UPDATE workflows SET status = ?3, updated_at = ?4 WHERE id = ?1 AND status = ?2",
                    params![after.id, before.status.as_str(), after.status.as_str(), at],
                )
                .map_err(SaveError::failed)?;
            if changed != 1 {
                return Err(SaveError::Conflict);
            }
            for (old, new) in before.stages.iter().zip(&after.stages) {
                if (old.status, &old.error) != (new.status, &new.error) {
                    let changed = tx
                        .execute(
                            "UPDATE workflow_stages SET status = ?5, error = ?6, updated_at = ?7
                             WHERE workflow_id = ?1 AND stage_index = ?2
                               AND status = ?3 AND error IS ?4",
                            params![
                                after.id,
                                new.index,
                                old.status.as_str(),
                                old.error,
                                new.status.as_str(),
                                new.error,
                                at
                            ],
                        )
                        .map_err(SaveError::failed)?;
                    if changed != 1 {
                        return Err(SaveError::Conflict);
                    }
                }
                for (old_task, new_task) in old.tasks.iter().zip(&new.tasks) {
                    if !save_task(tx, &after.id, new.index, old_task, new_task, &at)
                        .map_err(SaveError::Failed)?
                    {
                        return Err(SaveError::Conflict);
                    }
                }
            }
            Ok(())
        });
        match saved {
            Ok(()) => Ok(true),
            Err(SaveError::Conflict) => Ok(false),
            Err(SaveError::Failed(message)) => Err(message),
        }
    }

    /// Record an approval once; only a stage waiting for approval accepts it.
    pub fn approve(
        &self,
        id: &str,
        stage_index: u32,
        approved_at: &str,
        via: &str,
    ) -> Result<bool, String> {
        self.writer
            .write_tx(&self.db, TransactionBehavior::Deferred, |tx| {
                record_approval(tx, id, stage_index, approved_at, via)
            })
    }

    /// Select current gates directly. Scanning the first N active workflows would
    /// hide older approvals whenever enough running workflows stay busy.
    pub(crate) fn pending_approvals(&self) -> Result<Vec<PendingWorkflowApproval>, String> {
        self.db.read(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT w.id, w.updated_at, s.stage_index, s.stage_key, s.title,
                        (SELECT count(*) FROM workflow_tasks t
                         WHERE t.workflow_id = w.id AND t.stage_index = s.stage_index)
                 FROM workflows w JOIN workflow_stages s ON s.workflow_id = w.id
                 WHERE w.status = 'waiting_approval' AND s.status = 'waiting_approval'
                   AND s.requires_approval = 1 AND s.approved_at IS NULL
                   AND NOT EXISTS (SELECT 1 FROM workflow_stages prev
                       WHERE prev.workflow_id = w.id AND prev.stage_index < s.stage_index
                       AND prev.status <> 'done')
                 ORDER BY w.updated_at DESC, w.id",
                )
                .map_err(err)?;
            let rows = stmt
                .query_map([], |row| {
                    let stage_key: String = row.get(3)?;
                    Ok(PendingWorkflowApproval {
                        title: row
                            .get::<_, Option<String>>(4)?
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| stage_key.clone()),
                        task_count: row.get(5)?,
                        target: WorkflowApprovalTarget {
                            workflow_id: row.get(0)?,
                            workflow_updated_at: row.get(1)?,
                            stage_index: row.get(2)?,
                            stage_key,
                        },
                    })
                })
                .map_err(err)?;
            rows.collect::<Result<_, _>>().map_err(err)
        })
    }

    /// Take the SQLite write lock before checking the snapshot, host, expiry
    /// and approval. A competing desktop approval or takeover cannot slip
    /// between those checks and the normal approval write.
    pub(crate) fn approve_current(
        &self,
        target: &WorkflowApprovalTarget,
        fence: &LeaseFence,
        via: &str,
        approve: impl FnOnce(&mut Workflow, &str) -> bool,
    ) -> Result<Option<bool>, String> {
        self.writer
            .write_tx(&self.db, TransactionBehavior::Immediate, |tx| {
                let Some(mut workflow) = load(tx, &target.workflow_id)? else {
                    return Ok(None);
                };
                let Some(stage) = workflow.stages.iter().find(|s| {
                    s.index == target.stage_index
                        && s.key == target.stage_key
                        && s.requires_approval
                }) else {
                    return Ok(None);
                };
                let retry = stage.approved_at.is_some();
                if retry {
                    // A retry may arrive after the driver has already moved on.
                    if stage.approved_via.as_deref() != Some(via) {
                        return Ok(None);
                    }
                } else if workflow.status != WorkflowStatus::WaitingApproval
                    || workflow.updated_at != target.workflow_updated_at
                    || workflow.stages.iter().any(|s| {
                        s.index < target.stage_index && s.status != WorkflowStageStatus::Done
                    })
                {
                    return Ok(None);
                }
                let at = now();
                if !approve(&mut workflow, &at) || !approval_lease_live(tx, fence)? {
                    return Ok(None);
                }
                if retry {
                    return Ok(Some(false));
                }
                record_approval(tx, &target.workflow_id, target.stage_index, &at, via)
                    .map(|changed| changed.then_some(true))
            })
    }

    /// Outbox claim: pending → claimed. Only one caller can win; the winner gets
    /// the new claim generation.
    pub fn claim_task(&self, id: &str, stage_index: u32, key: &str) -> Result<Option<i64>, String> {
        self.claim_task_fenced(id, stage_index, key, None)
    }

    /// [`Self::claim_task`] that only lands while `fence` still owns the lease.
    pub fn claim_task_fenced(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        fence: Option<&LeaseFence>,
    ) -> Result<Option<i64>, String> {
        self.writer.write(&self.db, |conn| {
            let (epoch, owner) = fence_params(fence);
            conn.query_row(
                &format!(
                    "UPDATE workflow_tasks
                        SET status = 'claimed', claim_generation = claim_generation + 1,
                            claimed_at = ?4, updated_at = ?4
                      WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
                        AND status = 'pending' AND {CLAIMABLE} AND {}
                     RETURNING claim_generation",
                    optional_fence(5, 6)
                ),
                params![id, stage_index, key, now(), epoch, owner],
                |row| row.get(0),
            )
            .optional()
            .map_err(err)
        })
    }

    /// Renew a claim the caller still holds (right before launching it): a new
    /// generation and a fresh claim time. `None` when the claim is gone or the
    /// workflow / stage no longer accepts launches.
    pub fn refresh_claim(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
    ) -> Result<Option<i64>, String> {
        self.refresh_claim_fenced(id, stage_index, key, generation, None)
    }

    /// [`Self::refresh_claim`] that only lands while `fence` still owns the lease.
    pub fn refresh_claim_fenced(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        fence: Option<&LeaseFence>,
    ) -> Result<Option<i64>, String> {
        self.writer.write(&self.db, |conn| {
            let (epoch, owner) = fence_params(fence);
            conn.query_row(
                &format!(
                    "UPDATE workflow_tasks
                        SET claim_generation = claim_generation + 1, claimed_at = ?5, updated_at = ?5
                      WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
                        AND status = 'claimed' AND claim_generation = ?4 AND {CLAIMABLE} AND {}
                     RETURNING claim_generation",
                    optional_fence(6, 7)
                ),
                params![id, stage_index, key, generation, now(), epoch, owner],
                |row| row.get(0),
            )
            .optional()
            .map_err(err)
        })
    }

    /// Record the receipt binding of the claim holder's launch, before any session
    /// starts. Write-once: `false` when the claim is gone or another binding was
    /// already recorded.
    pub fn bind_receipt(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        binding_id: &str,
    ) -> Result<bool, String> {
        self.bind_receipt_fenced(id, stage_index, key, generation, binding_id, None, None)
    }

    /// [`Self::bind_receipt`] for a launch: in the same compare-and-set, record the
    /// launching host's lease epoch and the receipt time (V54, first write only), and
    /// when `fence` is given, land only while it still owns the lease.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_receipt_fenced(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        binding_id: &str,
        launch_epoch: Option<i64>,
        fence: Option<&LeaseFence>,
    ) -> Result<bool, String> {
        self.writer.write(&self.db, |conn| {
            let (epoch, owner) = fence_params(fence);
            let changed = conn
                .execute(
                    &format!(
                        "UPDATE workflow_tasks SET
                            launch_epoch = CASE WHEN receipt_binding_id IS NULL
                                THEN ?6 ELSE launch_epoch END,
                            launch_started_at = CASE WHEN receipt_binding_id IS NULL
                                THEN ?7 ELSE launch_started_at END,
                            receipt_binding_id = ?5
                         WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
                           AND status = 'claimed' AND claim_generation = ?4
                           AND (receipt_binding_id IS NULL OR receipt_binding_id = ?5)
                           AND {}",
                        optional_fence(8, 9)
                    ),
                    params![
                        id,
                        stage_index,
                        key,
                        generation,
                        binding_id,
                        launch_epoch,
                        now(),
                        epoch,
                        owner
                    ],
                )
                .map_err(err)?;
            Ok(changed == 1)
        })
    }

    /// Restart the staleness clock of a claim whose time cannot be trusted, without
    /// taking it from its holder (the generation is unchanged).
    pub fn rearm_claim(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
    ) -> Result<bool, String> {
        self.writer.write(&self.db, |conn| {
            let changed = conn
                .execute(
                    "UPDATE workflow_tasks SET claimed_at = ?5
                     WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
                       AND status = 'claimed' AND claim_generation = ?4",
                    params![id, stage_index, key, generation, now()],
                )
                .map_err(err)?;
            Ok(changed == 1)
        })
    }

    /// Whether this exact claim (same generation) is still `claimed` and has no
    /// receipt (docs/123 S4 review round 4).
    pub fn claim_is_outstanding_without_receipt(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
    ) -> Result<bool, String> {
        self.db.read(|conn| {
            conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM workflow_tasks
                    WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
                      AND status = 'claimed' AND claim_generation = ?4
                      AND receipt_binding_id IS NULL)",
                params![id, stage_index, key, generation],
                |row| row.get(0),
            )
            .map_err(err)
        })
    }

    /// Every claimed task, in any workflow (active or terminal).
    pub fn claimed_tasks(&self) -> Result<Vec<ClaimedTask>, String> {
        self.db.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT workflow_id, stage_index, task_key, claim_generation, claimed_at,
                            receipt_binding_id, launch_epoch, launch_started_at
                     FROM workflow_tasks WHERE status = 'claimed'
                     ORDER BY workflow_id, stage_index, rowid",
                )
                .map_err(err)?;
            let claimed = statement
                .query_map([], |row| {
                    Ok(ClaimedTask {
                        workflow_id: row.get(0)?,
                        stage_index: row.get(1)?,
                        task_key: row.get(2)?,
                        generation: row.get(3)?,
                        claimed_at: row.get(4)?,
                        receipt_binding_id: row.get(5)?,
                        launch_epoch: row.get(6)?,
                        launch_started_at: row.get(7)?,
                    })
                })
                .map_err(err)?
                .collect::<Result<_, _>>()
                .map_err(err)?;
            Ok(claimed)
        })
    }

    /// Settle a claimed task: running with its receipt binding, back to pending, or
    /// failed. Only the holder of `generation` can settle; `false` means the claim
    /// is gone.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_claim(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        status: WorkflowTaskStatus,
        binding_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<bool, String> {
        self.settle_claim_fenced(
            id,
            stage_index,
            key,
            generation,
            status,
            binding_id,
            error,
            None,
        )
    }

    /// [`Self::settle_claim`] that only lands while `fence` still owns the lease.
    /// Going back to pending also forgets the receipt and launch columns: the next
    /// claim is a new launch with its own receipt (S4: a fenced launch is released).
    #[allow(clippy::too_many_arguments)]
    pub fn settle_claim_fenced(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        status: WorkflowTaskStatus,
        binding_id: Option<&str>,
        error: Option<&str>,
        fence: Option<&LeaseFence>,
    ) -> Result<bool, String> {
        self.writer.write(&self.db, |conn| {
            settle_on(
                conn,
                (id, stage_index, key, generation),
                (status, binding_id, error),
                None,
                fence,
            )
        })
    }

    /// Recovery's settle (S4 review round 2): also requires the claim's receipt to
    /// still be exactly `expected_receipt` (`None` = no receipt). A receipt
    /// committed by another host after recovery read the claim makes it a no-op,
    /// so a stale recovery can never release (and wipe) a launch that started.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_recovered_claim_fenced(
        &self,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        status: WorkflowTaskStatus,
        binding_id: Option<&str>,
        error: Option<&str>,
        expected_receipt: Option<&str>,
        fence: Option<&LeaseFence>,
    ) -> Result<bool, String> {
        self.writer.write(&self.db, |conn| {
            settle_on(
                conn,
                (id, stage_index, key, generation),
                (status, binding_id, error),
                Some(expected_receipt),
                fence,
            )
        })
    }

    /// Release a claim that has **no** receipt back to pending, on `conn` (a
    /// caller's open write transaction), fenced. Used by recovery together with
    /// failing the orphan child in the same transaction (S4 review round 2).
    pub fn release_receiptless_on(
        conn: &DbWrite<'_>,
        id: &str,
        stage_index: u32,
        key: &str,
        generation: i64,
        fence: &LeaseFence,
    ) -> Result<bool, String> {
        settle_on(
            conn,
            (id, stage_index, key, generation),
            (WorkflowTaskStatus::Pending, None, None),
            Some(None),
            Some(fence),
        )
    }
}

/// The claim settle CAS. `receipt`: `None` = do not look at the receipt;
/// `Some(r)` = the claim's `receipt_binding_id` must be `r` (`NULL` for `None`).
fn settle_on(
    conn: &DbWrite<'_>,
    (id, stage_index, key, generation): (&str, u32, &str, i64),
    (status, binding_id, error): (WorkflowTaskStatus, Option<&str>, Option<&str>),
    receipt: Option<Option<&str>>,
    fence: Option<&LeaseFence>,
) -> Result<bool, String> {
    let (epoch, owner) = fence_params(fence);
    let changed = conn
        .execute(
            &format!(
                "UPDATE workflow_tasks SET status = ?4, binding_id = ?5, error = ?6, updated_at = ?7,
                    receipt_binding_id = CASE WHEN ?4 = 'pending'
                        THEN NULL ELSE receipt_binding_id END,
                    launch_epoch = CASE WHEN ?4 = 'pending' THEN NULL ELSE launch_epoch END,
                    launch_started_at = CASE WHEN ?4 = 'pending'
                        THEN NULL ELSE launch_started_at END
                 WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
                   AND status = 'claimed' AND claim_generation = ?8 AND {}
                   AND (?11 = 0 OR receipt_binding_id IS ?12)",
                optional_fence(9, 10)
            ),
            params![
                id,
                stage_index,
                key,
                status.as_str(),
                binding_id,
                error,
                now(),
                generation,
                epoch,
                owner,
                receipt.is_some(),
                receipt.flatten()
            ],
        )
        .map_err(err)?;
    Ok(changed == 1)
}

/// One task row of [`WorkflowRepository::save_progress`]. The reducer never
/// claims or settles claims, so a transition touching `claimed` is refused.
fn save_task(
    tx: &DbWrite<'_>,
    id: &str,
    stage_index: u32,
    old: &WorkflowTask,
    new: &WorkflowTask,
    at: &str,
) -> Result<bool, String> {
    let unchanged = (old.status, &old.binding_id, &old.result, &old.error)
        == (new.status, &new.binding_id, &new.result, &new.error);
    if unchanged {
        return Ok(true);
    }
    if old.status == WorkflowTaskStatus::Claimed || new.status == WorkflowTaskStatus::Claimed {
        return Err(format!(
            "progress save may not change claimed task '{}' of workflow '{id}'",
            new.key
        ));
    }
    let result = new
        .result
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(err)?;
    let changed = tx
        .execute(
            "UPDATE workflow_tasks SET status = ?6, binding_id = ?7, result_json = ?8,
                error = ?9, updated_at = ?10
             WHERE workflow_id = ?1 AND stage_index = ?2 AND task_key = ?3
               AND status = ?4 AND binding_id IS ?5",
            params![
                id,
                stage_index,
                new.key,
                old.status.as_str(),
                old.binding_id,
                new.status.as_str(),
                new.binding_id,
                result,
                new.error,
                at
            ],
        )
        .map_err(err)?;
    Ok(changed == 1)
}

fn insert_task(
    conn: &DbWrite<'_>,
    workflow_id: &str,
    stage_index: u32,
    task: &WorkflowTask,
    at: &str,
) -> Result<(), String> {
    let spec = serde_json::to_string(&task.spec).map_err(err)?;
    conn.execute(
        "INSERT INTO workflow_tasks (workflow_id, stage_index, task_key, spec_json, pool, status,
            binding_id, result_json, error, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9)",
        params![
            workflow_id,
            stage_index,
            task.key,
            spec,
            task.pool,
            task.status.as_str(),
            task.binding_id,
            task.error,
            at
        ],
    )
    .map_err(err)?;
    Ok(())
}

/// Called under BEGIN IMMEDIATE, after any wait for the database writer.
fn approval_lease_live(tx: &DbWrite<'_>, fence: &LeaseFence) -> Result<bool, String> {
    use crate::models::orchestration_lease::{
        LEASE_CLOCK_SKEW, LEASE_TTL, ORCHESTRATION_LEASE_NAME,
    };
    let heartbeat: Option<String> = tx
        .query_row(
            "SELECT heartbeat_at FROM orchestration_leases
         WHERE name = ?1 AND epoch = ?2 AND owner_id = ?3",
            params![ORCHESTRATION_LEASE_NAME, fence.epoch, fence.owner_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(err)?;
    let Some(heartbeat) = heartbeat.and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok())
    else {
        return Ok(false);
    };
    let age = chrono::Utc::now() - heartbeat.with_timezone(&chrono::Utc);
    Ok(age < LEASE_TTL && age >= -LEASE_CLOCK_SKEW)
}

fn record_approval(
    tx: &DbWrite<'_>,
    id: &str,
    stage_index: u32,
    approved_at: &str,
    via: &str,
) -> Result<bool, String> {
    let changed = tx
        .execute(
            "UPDATE workflow_stages SET approved_at = ?3, approved_via = ?4, updated_at = ?3
                     WHERE workflow_id = ?1 AND stage_index = ?2 AND approved_at IS NULL
                       AND status = 'waiting_approval'",
            params![id, stage_index, approved_at, via],
        )
        .map_err(err)?;
    if changed == 1 {
        // Keep the workflow among the most recently updated (the driver's
        // rescan lists active workflows by updated_at). Status is untouched, so
        // conditional progress saves are unaffected.
        tx.execute(
            "UPDATE workflows SET updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )
        .map_err(err)?;
    }
    Ok(changed == 1)
}

fn load(conn: &DbRead<'_>, id: &str) -> Result<Option<Workflow>, String> {
    let head = conn
        .query_row(
            "SELECT pools_json, status, created_at, updated_at FROM workflows WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    parse::<WorkflowStatus>(row.get(1)?)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(err)?;
    let Some((pools_json, status, created_at, updated_at)) = head else {
        return Ok(None);
    };
    let pools: BTreeMap<String, u32> = serde_json::from_str(&pools_json).unwrap_or_default();
    let mut stages = load_stages(conn, id)?;
    for stage in &mut stages {
        stage.tasks = load_tasks(conn, id, stage.index)?;
    }
    Ok(Some(Workflow {
        id: id.to_string(),
        status,
        pools,
        stages,
        created_at,
        updated_at,
    }))
}

fn load_stages(conn: &DbRead<'_>, id: &str) -> Result<Vec<WorkflowStage>, String> {
    conn.prepare(
        "SELECT stage_index, stage_key, title, requires_approval, status, approved_at,
            approved_via, error
         FROM workflow_stages WHERE workflow_id = ?1 ORDER BY stage_index",
    )
    .map_err(err)?
    .query_map(params![id], |row| {
        Ok(WorkflowStage {
            index: row.get(0)?,
            key: row.get(1)?,
            title: row.get(2)?,
            requires_approval: row.get(3)?,
            status: parse(row.get(4)?)?,
            approved_at: row.get(5)?,
            approved_via: row.get(6)?,
            error: row.get(7)?,
            tasks: Vec::new(),
        })
    })
    .map_err(err)?
    .collect::<Result<_, _>>()
    .map_err(err)
}

fn load_tasks(conn: &DbRead<'_>, id: &str, stage_index: u32) -> Result<Vec<WorkflowTask>, String> {
    // rowid keeps declaration order (tasks are inserted in order, never re-inserted).
    conn.prepare(
        "SELECT task_key, spec_json, pool, status, binding_id, result_json, error
         FROM workflow_tasks WHERE workflow_id = ?1 AND stage_index = ?2 ORDER BY rowid",
    )
    .map_err(err)?
    .query_map(params![id, stage_index], |row| {
        let spec_json: String = row.get(1)?;
        let result_json: Option<String> = row.get(5)?;
        Ok(WorkflowTask {
            key: row.get(0)?,
            spec: serde_json::from_str(&spec_json).unwrap_or_default(),
            pool: row.get(2)?,
            status: parse(row.get(3)?)?,
            binding_id: row.get(4)?,
            result: result_json.and_then(|text| serde_json::from_str(&text).ok()),
            error: row.get(6)?,
        })
    })
    .map_err(err)?
    .collect::<Result<_, _>>()
    .map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::workflow_engine::initial_workflow;

    fn repo() -> WorkflowRepository {
        WorkflowRepository::new(Arc::new(Database::new_in_memory().unwrap()))
    }

    fn sample() -> Workflow {
        let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
            "workflowId": "wf",
            "pools": {"codex": 2},
            "stages": [
                {"key": "plan", "tasks": [{"key": "a", "prompt": "p", "resultSchema": {"type": "object"}}]},
                {"key": "impl", "requiresApproval": true,
                 "tasks": [{"key": "z", "prompt": "z"}, {"key": "b", "prompt": "b", "cliTool": "codex"}]}
            ]
        }))
        .unwrap();
        initial_workflow(&request, "t0")
    }

    /// The sample with stage 0 running, as the reducer leaves it before claiming.
    fn started(repo: &WorkflowRepository) -> Workflow {
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        let mut running = fresh.clone();
        running.stages[0].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&fresh, &running).unwrap());
        repo.get("wf").unwrap().unwrap()
    }

    /// Round 3 item 4: claims and renewals need a live workflow and a running
    /// stage, checked in the same statement.
    #[test]
    fn claims_and_renewals_require_a_live_workflow_and_running_stage() {
        let repo = repo();
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        assert!(
            repo.claim_task("wf", 0, "a").unwrap().is_none(),
            "stage not running yet"
        );
        let mut started = fresh.clone();
        started.stages[0].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&fresh, &started).unwrap());
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        let mut failed = started.clone();
        failed.status = WorkflowStatus::Failed;
        assert!(repo.save_progress(&started, &failed).unwrap());
        assert!(
            repo.refresh_claim("wf", 0, "a", generation)
                .unwrap()
                .is_none(),
            "renewed a claim in a failed workflow"
        );

        let repo = WorkflowRepository::new(Arc::new(Database::new_in_memory().unwrap()));
        let started = {
            repo.insert(&fresh).unwrap();
            let mut running = fresh.clone();
            running.stages[0].status = WorkflowStageStatus::Running;
            repo.save_progress(&fresh, &running).unwrap();
            running
        };
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        let mut stage_failed = started.clone();
        stage_failed.stages[0].status = WorkflowStageStatus::Failed;
        assert!(repo.save_progress(&started, &stage_failed).unwrap());
        assert!(
            repo.refresh_claim("wf", 0, "a", generation)
                .unwrap()
                .is_none(),
            "renewed a claim in a failed stage"
        );
        assert!(repo.claim_task("wf", 1, "z").unwrap().is_none());
    }

    /// Round 3 item 1: the receipt binding is write-once per claim and only for
    /// the claim's holder.
    #[test]
    fn bind_receipt_is_write_once_for_the_holder() {
        let repo = repo();
        started(&repo);
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        assert!(!repo
            .bind_receipt("wf", 0, "a", generation + 1, "x")
            .unwrap());
        assert!(repo
            .bind_receipt("wf", 0, "a", generation, "child")
            .unwrap());
        assert!(repo
            .bind_receipt("wf", 0, "a", generation, "child")
            .unwrap());
        assert!(!repo
            .bind_receipt("wf", 0, "a", generation, "other")
            .unwrap());
        assert_eq!(
            claim_of(&repo, "a").unwrap().receipt_binding_id.as_deref(),
            Some("child")
        );
    }

    /// Round 3 item 3: an approval also bumps the workflow's updated_at, so the
    /// driver's rescan (newest first) keeps it in view.
    #[test]
    fn approval_bumps_the_workflow_timestamp() {
        let repo = repo();
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        let mut waiting = fresh.clone();
        waiting.stages[1].status = WorkflowStageStatus::WaitingApproval;
        repo.save_progress(&fresh, &waiting).unwrap();
        repo.db
            .connection()
            .unwrap()
            .execute(
                "UPDATE workflows SET updated_at = '2000-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        assert!(repo.approve("wf", 1, "t1", "desktop").unwrap());
        assert_ne!(
            repo.get("wf").unwrap().unwrap().updated_at,
            "2000-01-01T00:00:00Z"
        );
    }

    #[test]
    fn round_trips_and_rejects_duplicates() {
        let repo = repo();
        let workflow = sample();
        repo.insert(&workflow).unwrap();
        let loaded = repo.get("wf").unwrap().unwrap();
        assert_eq!(loaded.stages, workflow.stages);
        assert_eq!(loaded.pools.get("codex"), Some(&2));
        // Declaration order survives even when keys are not sorted.
        assert_eq!(loaded.stages[1].tasks[0].key, "z");
        assert!(repo
            .insert(&workflow)
            .unwrap_err()
            .contains("already exists"));
        assert!(repo.get("missing").unwrap().is_none());
    }

    #[test]
    fn claim_is_compare_and_set() {
        let repo = repo();
        started(&repo);
        let generation = repo.claim_task("wf", 0, "a").unwrap().expect("claimed");
        assert_eq!(generation, 1);
        assert!(
            repo.claim_task("wf", 0, "a").unwrap().is_none(),
            "second claim must lose"
        );
        let running = WorkflowTaskStatus::Running;
        assert!(repo
            .settle_claim("wf", 0, "a", generation, running, Some("child"), None)
            .unwrap());
        let failed = WorkflowTaskStatus::Failed;
        assert!(!repo
            .settle_claim("wf", 0, "a", generation, failed, None, Some("late"))
            .unwrap());
        let task = &repo.get("wf").unwrap().unwrap().stages[0].tasks[0];
        assert_eq!(task.status, WorkflowTaskStatus::Running);
        assert_eq!(task.binding_id.as_deref(), Some("child"));
    }

    fn claim_of(repo: &WorkflowRepository, key: &str) -> Option<ClaimedTask> {
        repo.claimed_tasks()
            .unwrap()
            .into_iter()
            .find(|claim| claim.task_key == key)
    }

    fn task_of(repo: &WorkflowRepository, stage: usize, key: &str) -> WorkflowTask {
        repo.get("wf").unwrap().unwrap().stages[stage]
            .tasks
            .iter()
            .find(|task| task.key == key)
            .unwrap()
            .clone()
    }

    fn updated_at(repo: &WorkflowRepository, key: &str) -> String {
        repo.db
            .connection()
            .unwrap()
            .query_row(
                "SELECT updated_at FROM workflow_tasks WHERE task_key = ?1",
                [key],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Two drivers on one database (Codex repro, docs/121 3.1b item 3): driver A
    /// claims, driver B's recovery releases the claim as stale and B claims again.
    /// A's late settle and renewal must miss B's claim; so must a recovery pass
    /// that read the old generation.
    #[test]
    fn two_driver_race_cannot_settle_a_newer_claim() {
        let repo = repo();
        started(&repo);
        let (pending, running) = (WorkflowTaskStatus::Pending, WorkflowTaskStatus::Running);
        let gen_a = repo.claim_task("wf", 0, "a").unwrap().expect("A claims");
        // B's recovery read the claim (generation A) and releases it.
        assert_eq!(claim_of(&repo, "a").unwrap().generation, gen_a);
        assert!(repo
            .settle_claim("wf", 0, "a", gen_a, pending, None, None)
            .unwrap());
        let gen_b = repo.claim_task("wf", 0, "a").unwrap().expect("B claims");
        assert_eq!(gen_b, gen_a + 1);

        // A's dispatch finishes late; a second B recovery pass replays the old read.
        assert!(repo.refresh_claim("wf", 0, "a", gen_a).unwrap().is_none());
        assert!(!repo.rearm_claim("wf", 0, "a", gen_a).unwrap());
        assert!(!repo
            .settle_claim("wf", 0, "a", gen_a, running, Some("dup"), None)
            .unwrap());
        assert!(!repo
            .settle_claim("wf", 0, "a", gen_a, pending, None, None)
            .unwrap());
        assert_eq!(claim_of(&repo, "a").unwrap().generation, gen_b);

        let renewed = repo
            .refresh_claim("wf", 0, "a", gen_b)
            .unwrap()
            .expect("B renews");
        assert_eq!(renewed, gen_b + 1);
        assert!(
            !repo
                .settle_claim("wf", 0, "a", gen_b, running, Some("b"), None)
                .unwrap(),
            "renewal retires the old generation"
        );
        assert!(repo
            .settle_claim("wf", 0, "a", renewed, running, Some("b"), None)
            .unwrap());
        let task = task_of(&repo, 0, "a");
        assert_eq!(task.status, WorkflowTaskStatus::Running);
        assert_eq!(task.binding_id.as_deref(), Some("b"));
    }

    fn claimed_recently(repo: &WorkflowRepository, key: &str) -> bool {
        let claimed_at = claim_of(repo, key).unwrap().claimed_at.unwrap();
        let claimed_at = chrono::DateTime::parse_from_rfc3339(&claimed_at).unwrap();
        (chrono::Utc::now() - claimed_at.with_timezone(&chrono::Utc))
            .num_seconds()
            .abs()
            < 60
    }

    fn set_claimed_at(repo: &WorkflowRepository, at: &str) {
        repo.db
            .connection()
            .unwrap()
            .execute("UPDATE workflow_tasks SET claimed_at = ?1", [at])
            .unwrap();
    }

    /// Renewal restarts the claim clock with a new generation; rearming restarts
    /// it but keeps the holder's generation.
    #[test]
    fn renew_and_rearm_reset_claimed_at() {
        let repo = repo();
        started(&repo);
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        assert!(claimed_recently(&repo, "a"));
        set_claimed_at(&repo, "2000-01-01T00:00:00Z");
        let renewed = repo
            .refresh_claim("wf", 0, "a", generation)
            .unwrap()
            .unwrap();
        assert!(claimed_recently(&repo, "a"), "renewal keeps the old clock");
        set_claimed_at(&repo, "2999-01-01T00:00:00Z");
        assert!(repo.rearm_claim("wf", 0, "a", renewed).unwrap());
        assert_eq!(claim_of(&repo, "a").unwrap().generation, renewed);
        assert!(claimed_recently(&repo, "a"), "rearm keeps the future clock");
    }

    #[test]
    fn rearm_resets_claimed_at_and_keeps_the_generation() {
        let repo = repo();
        started(&repo);
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        repo.db
            .connection()
            .unwrap()
            .execute(
                "UPDATE workflow_tasks SET claimed_at = '2999-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        assert!(repo.rearm_claim("wf", 0, "a", generation).unwrap());
        let claim = claim_of(&repo, "a").unwrap();
        assert_eq!(claim.generation, generation);
        let claimed_at = chrono::DateTime::parse_from_rfc3339(&claim.claimed_at.unwrap()).unwrap();
        let distance = chrono::Utc::now() - claimed_at.with_timezone(&chrono::Utc);
        assert!(distance.num_seconds().abs() < 60);
    }

    /// Codex repro (round 2, item 1): A and B read the new workflow; A claims and
    /// settles 'a' to running; B's stale reduction must neither put 'a' back to
    /// pending nor let B claim it again. A stale snapshot holding 'a' as claimed
    /// must not resurrect the claim either.
    #[test]
    fn stale_progress_save_cannot_resurrect_a_settled_task() {
        let repo = repo();
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        let read_by_b = repo.get("wf").unwrap().unwrap();
        let mut by_a = read_by_b.clone();
        by_a.stages[0].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&read_by_b, &by_a).unwrap());
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        let running = WorkflowTaskStatus::Running;
        assert!(repo
            .settle_claim("wf", 0, "a", generation, running, Some("child-a"), None)
            .unwrap());

        // B's stale reduction of the fresh workflow.
        let mut by_b = read_by_b.clone();
        by_b.stages[0].status = WorkflowStageStatus::Running;
        by_b.stages[0].tasks[0].error = Some("stale".into());
        assert!(!repo.save_progress(&read_by_b, &by_b).unwrap(), "conflict");
        let task = task_of(&repo, 0, "a");
        assert_eq!(task.status, WorkflowTaskStatus::Running);
        assert_eq!(task.binding_id.as_deref(), Some("child-a"));
        assert!(task.error.is_none(), "conflicting save must write nothing");
        assert!(repo.claim_task("wf", 0, "a").unwrap().is_none());

        // A stale snapshot from while 'a' was claimed.
        let mut claimed_view = repo.get("wf").unwrap().unwrap();
        claimed_view.stages[0].tasks[0].status = WorkflowTaskStatus::Claimed;
        claimed_view.stages[0].tasks[0].binding_id = None;
        let mut reduced = claimed_view.clone();
        reduced.stages[1].tasks[0].error = Some("other".into());
        assert!(
            repo.save_progress(&claimed_view, &reduced).unwrap(),
            "the unrelated transition still applies"
        );
        assert_eq!(task_of(&repo, 0, "a").status, WorkflowTaskStatus::Running);
        assert!(claim_of(&repo, "a").is_none());

        // A reducer output that tries to write a claim is refused outright.
        let current = repo.get("wf").unwrap().unwrap();
        let mut forged = current.clone();
        forged.stages[0].tasks[0].status = WorkflowTaskStatus::Claimed;
        assert!(repo.save_progress(&current, &forged).is_err());
        assert_eq!(task_of(&repo, 0, "a").status, WorkflowTaskStatus::Running);
    }

    /// Each changed row is checked against its own prior state, and a conflict
    /// anywhere writes nothing (not even the rows before it).
    #[test]
    fn every_changed_row_checks_its_own_prior_state() {
        // Task row: another writer finished 'a' (running → done); the stale save
        // wants running → failed, plus earlier workflow and stage changes.
        let repo = repo();
        let fresh = started(&repo);
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        let running = WorkflowTaskStatus::Running;
        repo.settle_claim("wf", 0, "a", generation, running, Some("c1"), None)
            .unwrap();
        let read = repo.get("wf").unwrap().unwrap();
        let mut done = read.clone();
        done.stages[0].tasks[0].status = WorkflowTaskStatus::Done;
        assert!(repo.save_progress(&read, &done).unwrap());
        let mut stale = read.clone();
        stale.status = WorkflowStatus::Failed;
        stale.stages[0].error = Some("stale".into());
        stale.stages[0].tasks[0].status = WorkflowTaskStatus::Failed;
        assert!(!repo.save_progress(&read, &stale).unwrap());
        let now = repo.get("wf").unwrap().unwrap();
        assert_eq!(
            now.status,
            WorkflowStatus::Running,
            "partial save committed"
        );
        assert!(now.stages[0].error.is_none(), "partial save committed");
        assert_eq!(now.stages[0].tasks[0].status, WorkflowTaskStatus::Done);

        // Workflow row: another writer failed the workflow; a stale save that
        // only touches a task must not apply.
        let repo = WorkflowRepository::new(Arc::new(Database::new_in_memory().unwrap()));
        repo.insert(&fresh).unwrap();
        let mut failed = fresh.clone();
        failed.status = WorkflowStatus::Failed;
        assert!(repo.save_progress(&fresh, &failed).unwrap());
        let mut stale = fresh.clone();
        stale.stages[1].tasks[0].error = Some("stale".into());
        assert!(!repo.save_progress(&fresh, &stale).unwrap());
        assert!(task_of(&repo, 1, "z").error.is_none());
    }

    /// Only rows the reducer changed are written; a claimed row and its claim
    /// columns are never touched.
    #[test]
    fn save_progress_skips_claimed_and_unchanged_rows() {
        let repo = repo();
        started(&repo);
        repo.db
            .connection()
            .unwrap()
            .execute("UPDATE workflow_tasks SET updated_at = 'before'", [])
            .unwrap();
        let generation = repo.claim_task("wf", 0, "a").unwrap().unwrap();
        let claim = claim_of(&repo, "a").unwrap();
        let before = repo.get("wf").unwrap().unwrap();
        let mut after = before.clone();
        after.stages[1].tasks[1].error = Some("changed".into());
        assert!(repo.save_progress(&before, &after).unwrap());
        assert_eq!(claim_of(&repo, "a"), Some(claim));
        assert_eq!(claim_of(&repo, "a").unwrap().generation, generation);
        assert_eq!(updated_at(&repo, "z"), "before", "unchanged row touched");
        assert_ne!(updated_at(&repo, "b"), "before", "changed row not saved");
        assert_eq!(task_of(&repo, 1, "b").error.as_deref(), Some("changed"));
    }

    #[test]
    fn approval_survives_progress_saves_and_only_applies_when_waiting() {
        let repo = repo();
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        assert!(
            !repo.approve("wf", 1, "t1", "desktop").unwrap(),
            "not waiting yet"
        );
        let mut waiting = fresh.clone();
        waiting.stages[1].status = WorkflowStageStatus::WaitingApproval;
        assert!(repo.save_progress(&fresh, &waiting).unwrap());
        assert!(repo.approve("wf", 1, "t1", "desktop").unwrap());
        assert!(!repo.approve("wf", 1, "t2", "mcp").unwrap(), "idempotent");
        // A snapshot from before the approval (approved_at = None) must not erase it.
        let mut running = waiting.clone();
        running.stages[1].status = WorkflowStageStatus::Running;
        assert!(repo.save_progress(&waiting, &running).unwrap());
        let stage = &repo.get("wf").unwrap().unwrap().stages[1];
        assert_eq!(stage.approved_at.as_deref(), Some("t1"));
        assert_eq!(stage.approved_via.as_deref(), Some("desktop"));
    }

    #[test]
    fn lists_active_workflows_only_when_asked() {
        let repo = repo();
        let fresh = sample();
        repo.insert(&fresh).unwrap();
        assert_eq!(repo.list(true, 10).unwrap().len(), 1);
        let mut done = fresh.clone();
        done.status = WorkflowStatus::Done;
        done.stages[0].tasks[0].result = Some(serde_json::json!({"x": 1}));
        assert!(repo.save_progress(&fresh, &done).unwrap());
        assert!(repo.list(true, 10).unwrap().is_empty());
        let all = repo.list(false, 10).unwrap();
        assert_eq!(
            all[0].stages[0].tasks[0].result,
            Some(serde_json::json!({"x": 1}))
        );
    }
}
