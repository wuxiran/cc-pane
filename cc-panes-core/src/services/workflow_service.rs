//! Staged workflow service (docs/114): persistence + observation + recovery.
//!
//! The service never launches sessions itself. [`WorkflowService::advance`]
//! returns claimed [`DispatchJob`]s; the orchestrator driver dispatches them and
//! reports back through [`WorkflowService::dispatch_succeeded`] /
//! [`WorkflowService::dispatch_failed`].

use crate::models::task_binding::{TaskBinding, TaskBindingStatus};
use crate::models::workflow::*;
use crate::repository::{ClaimedTask, WorkflowRepository};
use crate::services::workflow_engine::{self, TaskRef};
use crate::services::TaskBindingService;
use crate::utils::error::{AppError, AppResult};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tracing::{debug, info, warn};

/// Metadata key on a child binding pointing back at its workflow task (the receipt).
pub const WORKFLOW_TASK_METADATA_KEY: &str = "workflowTask";

type Waker = Arc<dyn Fn(&str) + Send + Sync>;

/// A claim with no receipt is released (re-dispatched) by shared recovery only
/// after it has been neither taken nor renewed for this long. The driver renews a claim right before
/// each launch, so this bounds one launch (worst case ~50 s), not a whole batch.
pub const STALE_CLAIM_AGE: chrono::Duration = chrono::Duration::minutes(10);
/// Progress-save attempts before [`WorkflowService::advance`] gives up.
const ADVANCE_ATTEMPTS: usize = 8;
/// How far in the future a claim time may be before it is distrusted (clock skew
/// between processes, or this clock jumped back).
pub const CLAIM_CLOCK_SKEW: chrono::Duration = chrono::Duration::minutes(2);

#[derive(Debug, Clone, PartialEq)]
pub struct DispatchJob {
    pub workflow_id: String,
    pub stage_index: u32,
    pub stage_key: String,
    pub task_key: String,
    pub spec: WorkflowTaskSpec,
    /// Prompt with earlier stage results already substituted.
    pub prompt: String,
    /// Proof of claim ownership; every settle compares it (docs/121 3.1b).
    pub claim_generation: i64,
}

impl DispatchJob {
    /// Metadata to put on the child binding. The dispatcher must also record the
    /// binding with [`WorkflowService::bind_receipt`] before starting a session.
    pub fn receipt_metadata(&self) -> Value {
        json!({ WORKFLOW_TASK_METADATA_KEY: {
            "workflowId": self.workflow_id,
            "stageIndex": self.stage_index,
            "taskKey": self.task_key,
            "claimGeneration": self.claim_generation,
        }})
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdvanceOutcome {
    pub workflow: Workflow,
    pub jobs: Vec<DispatchJob>,
    pub entered_approval: Option<u32>,
    /// Persisted state changed during this pass.
    pub changed: bool,
}

/// What to do with a task left `claimed` by a crash (docs/114 §6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimRecovery {
    /// No receipt binding and the claim is stale: no session can exist, dispatch again.
    Release,
    /// Receipt binding with a session: adopt it, never re-dispatch.
    Adopt(String),
    /// Receipt binding without a session: cannot prove no session started.
    Fail(String),
    /// No receipt but the claim is fresh: a launch may still be in flight.
    Wait,
    /// No receipt and the claim time cannot be trusted: restart its clock (same
    /// generation) so it becomes releasable after [`STALE_CLAIM_AGE`].
    Rearm,
}

/// Who else may be launching claimed tasks while recovery runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryMode {
    /// Startup of the only driver on this database (the desktop: single-instance
    /// guard, one orchestrator loop, receipts written before sessions start).
    /// Nothing can be mid-launch, so a claim without a receipt is released at once.
    ExclusiveStartup,
    /// Any other pass (safety ticks, a future shared driver): claims without a
    /// receipt wait until stale.
    Shared,
}

/// Outcome of one recovery pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Workflows with at least one claim settled in this pass.
    pub settled: Vec<String>,
    /// Workflows whose claims could not all be resolved (an error part-way). They
    /// must not be advanced until a later pass completes them.
    pub incomplete: Vec<String>,
}

/// How old a claim is, judged from its claim time (docs/121 3.1b timestamp policy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimAge {
    /// Taken or renewed less than [`STALE_CLAIM_AGE`] ago (or slightly in the future).
    Fresh,
    Stale,
    /// Malformed, or more than [`CLAIM_CLOCK_SKEW`] in the future.
    Untrusted,
}

pub fn claim_age(claimed_at: Option<&str>, now: DateTime<Utc>) -> ClaimAge {
    let Some(Ok(taken)) = claimed_at.map(DateTime::parse_from_rfc3339) else {
        return ClaimAge::Untrusted;
    };
    let taken = taken.with_timezone(&Utc);
    if taken > now + CLAIM_CLOCK_SKEW {
        ClaimAge::Untrusted
    } else if now - taken >= STALE_CLAIM_AGE {
        ClaimAge::Stale
    } else {
        ClaimAge::Fresh
    }
}

/// Receipt evidence decides at once, whatever the age; only releasing a claim
/// without a receipt waits for staleness.
pub fn claim_recovery(receipt: Option<&TaskBinding>, age: ClaimAge) -> ClaimRecovery {
    match (receipt, age) {
        (Some(binding), _) if binding.session_id.as_deref().is_some_and(|s| !s.is_empty()) => {
            ClaimRecovery::Adopt(binding.id.clone())
        }
        (Some(binding), _) => ClaimRecovery::Fail(binding.id.clone()),
        (None, ClaimAge::Stale) => ClaimRecovery::Release,
        (None, ClaimAge::Fresh) => ClaimRecovery::Wait,
        (None, ClaimAge::Untrusted) => ClaimRecovery::Rearm,
    }
}

/// Map a child binding to what the reducer needs.
pub fn observe_binding(binding: Option<&TaskBinding>) -> ChildObservation {
    let Some(binding) = binding else {
        return ChildObservation::Missing;
    };
    match binding.status {
        TaskBindingStatus::Completed => ChildObservation::Completed {
            result: binding
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("result"))
                .cloned(),
        },
        TaskBindingStatus::Failed => ChildObservation::Failed {
            reason: binding.completion_summary.clone(),
        },
        _ => ChildObservation::Active,
    }
}

pub struct WorkflowService {
    repo: Arc<WorkflowRepository>,
    waker: parking_lot::RwLock<Option<Waker>>,
    /// Test seam: runs once right before the next progress save (a concurrent writer).
    #[cfg(test)]
    before_save: parking_lot::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl WorkflowService {
    pub fn new(repo: Arc<WorkflowRepository>) -> Self {
        Self {
            repo,
            waker: parking_lot::RwLock::new(None),
            #[cfg(test)]
            before_save: parking_lot::Mutex::new(None),
        }
    }

    /// The driver installs this to be woken when a workflow may advance.
    pub fn set_waker(&self, waker: Waker) {
        *self.waker.write() = Some(waker);
    }

    pub fn wake(&self, workflow_id: &str) {
        if let Some(waker) = self.waker.read().as_ref().cloned() {
            waker(workflow_id);
        }
    }

    pub fn create(&self, request: CreateWorkflowRequest) -> AppResult<Workflow> {
        workflow_engine::validate_create(&request).map_err(AppError::from)?;
        let now = chrono::Utc::now().to_rfc3339();
        let workflow = workflow_engine::initial_workflow(&request, &now);
        self.repo.insert(&workflow).map_err(AppError::from)?;
        info!(workflow_id = %workflow.id, stages = workflow.stages.len(), "workflow created");
        self.wake(&workflow.id);
        Ok(workflow)
    }

    pub fn get(&self, id: &str) -> AppResult<Option<Workflow>> {
        self.repo.get(id).map_err(AppError::from)
    }

    pub fn list(&self, active_only: bool, limit: u32) -> AppResult<Vec<Workflow>> {
        self.repo
            .list(active_only, limit.clamp(1, 200))
            .map_err(AppError::from)
    }

    /// Approve a stage waiting for approval. Repeating is a no-op.
    pub fn approve_stage(
        &self,
        id: &str,
        selector: StageSelector,
        via: &str,
    ) -> AppResult<Workflow> {
        let mut workflow = self
            .get(id)?
            .ok_or_else(|| AppError::from(format!("workflow '{id}' not found")))?;
        let now = chrono::Utc::now().to_rfc3339();
        let (index, changed) = workflow_engine::approve(&mut workflow, &selector, via, &now)
            .map_err(AppError::from)?;
        if changed {
            self.repo
                .approve(id, index, &now, via)
                .map_err(AppError::from)?;
            info!(workflow_id = %id, stage_index = index, via, "workflow stage approved");
            self.wake(id);
        }
        self.get(id)?
            .ok_or_else(|| AppError::from(format!("workflow '{id}' not found")))
    }

    /// Observe children, reduce, persist and claim what may start now. A
    /// conflicting concurrent write makes it reload and reduce again.
    pub fn advance(
        &self,
        id: &str,
        bindings: &TaskBindingService,
    ) -> AppResult<Option<AdvanceOutcome>> {
        for _ in 0..ADVANCE_ATTEMPTS {
            let Some(workflow) = self.get(id)? else {
                return Ok(None);
            };
            if let Some(outcome) = self.advance_snapshot(workflow, bindings)? {
                return Ok(Some(outcome));
            }
            info!(workflow_id = %id, "workflow changed underneath a progress save; reducing again");
        }
        Err(AppError::from(format!(
            "workflow '{id}' kept changing during {ADVANCE_ATTEMPTS} progress saves"
        )))
    }

    /// One attempt from `workflow` as read. `None` when the progress save lost to
    /// a concurrent write (nothing was persisted or claimed).
    fn advance_snapshot(
        &self,
        workflow: Workflow,
        bindings: &TaskBindingService,
    ) -> AppResult<Option<AdvanceOutcome>> {
        if workflow.status.is_terminal() {
            return Ok(Some(AdvanceOutcome {
                workflow,
                jobs: Vec::new(),
                entered_approval: None,
                changed: false,
            }));
        }
        if bindings.get(&workflow.id)?.is_none() {
            return self.fail_orphan(workflow);
        }
        let mut observations = HashMap::new();
        for task in workflow.stages.iter().flat_map(|stage| &stage.tasks) {
            if let (WorkflowTaskStatus::Running, Some(binding_id)) =
                (task.status, task.binding_id.as_ref())
            {
                let child = bindings.get(binding_id)?;
                observations.insert(binding_id.clone(), observe_binding(child.as_ref()));
            }
        }
        let reduction = workflow_engine::reduce(workflow.clone(), &observations);
        let changed = reduction.workflow != workflow;
        if changed && !self.save(&workflow, &reduction.workflow)? {
            return Ok(None);
        }
        let jobs = self.claim_batch(&reduction.workflow, &reduction.dispatch)?;
        Ok(Some(AdvanceOutcome {
            workflow: reduction.workflow,
            jobs,
            entered_approval: reduction.entered_approval,
            changed,
        }))
    }

    fn save(&self, before: &Workflow, after: &Workflow) -> AppResult<bool> {
        #[cfg(test)]
        {
            let hook = self.before_save.lock().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        self.repo
            .save_progress(before, after)
            .map_err(AppError::from)
    }

    /// Claim every picked task, or none: if one claim errors, the ones already
    /// taken in this batch go back to pending (by generation) before the error is
    /// returned, so no job is dropped while its task stays claimed.
    fn claim_batch(&self, workflow: &Workflow, picked: &[TaskRef]) -> AppResult<Vec<DispatchJob>> {
        let mut jobs = Vec::new();
        for task in picked {
            match self.claim(workflow, task) {
                Ok(Some(job)) => jobs.push(job),
                Ok(None) => {}
                Err(error) => {
                    for job in &jobs {
                        if let Err(unwind) =
                            self.settle(job, WorkflowTaskStatus::Pending, None, None)
                        {
                            warn!(workflow_id = %job.workflow_id, task_key = %job.task_key, %unwind, "workflow claim unwind failed");
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(jobs)
    }

    fn claim(&self, workflow: &Workflow, picked: &TaskRef) -> AppResult<Option<DispatchJob>> {
        let Some(claim_generation) = self
            .repo
            .claim_task(&workflow.id, picked.stage_index, &picked.task_key)
            .map_err(AppError::from)?
        else {
            return Ok(None);
        };
        let Some(stage) = workflow.stages.get(picked.stage_index as usize) else {
            return Ok(None);
        };
        let Some(task) = stage.tasks.iter().find(|task| task.key == picked.task_key) else {
            return Ok(None);
        };
        Ok(Some(DispatchJob {
            workflow_id: workflow.id.clone(),
            stage_index: picked.stage_index,
            stage_key: stage.key.clone(),
            task_key: picked.task_key.clone(),
            prompt: workflow_engine::render_prompt(&task.spec.prompt, workflow, picked.stage_index),
            spec: task.spec.clone(),
            claim_generation,
        }))
    }

    fn fail_orphan(&self, before: Workflow) -> AppResult<Option<AdvanceOutcome>> {
        warn!(workflow_id = %before.id, "workflow parent binding deleted; failing workflow");
        let mut workflow = before.clone();
        workflow.status = WorkflowStatus::Failed;
        if let Some(stage) = workflow
            .stages
            .iter_mut()
            .find(|stage| stage.status != WorkflowStageStatus::Done)
        {
            stage.status = WorkflowStageStatus::Failed;
            stage.error = Some("parent binding deleted".into());
        }
        if !self.save(&before, &workflow)? {
            return Ok(None);
        }
        Ok(Some(AdvanceOutcome {
            workflow,
            jobs: Vec::new(),
            entered_approval: None,
            changed: true,
        }))
    }

    /// Record the launched child. `false` (no wake) when the claim was lost
    /// meanwhile; recovery then adopts the receipt.
    pub fn dispatch_succeeded(&self, job: &DispatchJob, binding_id: &str) -> AppResult<bool> {
        let settled = self.settle(job, WorkflowTaskStatus::Running, Some(binding_id), None)?;
        if settled {
            // A very fast child may have finished before it was attached; look again.
            self.wake(&job.workflow_id);
        }
        Ok(settled)
    }

    pub fn dispatch_failed(&self, job: &DispatchJob, error: &str) -> AppResult<bool> {
        let settled = self.settle(job, WorkflowTaskStatus::Failed, None, Some(error))?;
        if settled {
            self.wake(&job.workflow_id);
        }
        Ok(settled)
    }

    /// Record the receipt binding named by `metadata` (as built by
    /// [`DispatchJob::receipt_metadata`]) on its claimed task. Dispatchers call this
    /// after creating the child binding and before starting any session. `None`:
    /// the metadata carries no workflow pointer; `Some(false)`: the claim is gone
    /// (or another receipt was recorded), so do not launch.
    pub fn bind_receipt(&self, metadata: &Value, binding_id: &str) -> AppResult<Option<bool>> {
        let Some(pointer) = metadata.get(WORKFLOW_TASK_METADATA_KEY) else {
            return Ok(None);
        };
        let (Some(id), Some(stage_index), Some(key), Some(generation)) = (
            pointer.get("workflowId").and_then(Value::as_str),
            pointer
                .get("stageIndex")
                .and_then(Value::as_u64)
                .and_then(|index| u32::try_from(index).ok()),
            pointer.get("taskKey").and_then(Value::as_str),
            pointer.get("claimGeneration").and_then(Value::as_i64),
        ) else {
            return Err(AppError::from(format!(
                "malformed workflow receipt pointer: {pointer}"
            )));
        };
        self.repo
            .bind_receipt(id, stage_index, key, generation, binding_id)
            .map(Some)
            .map_err(AppError::from)
    }

    /// Re-check and renew the job's claim right before launching it. `false`
    /// means the claim was released or re-claimed meanwhile: do not launch.
    pub fn renew_claim(&self, job: &mut DispatchJob) -> AppResult<bool> {
        let renewed = self
            .repo
            .refresh_claim(
                &job.workflow_id,
                job.stage_index,
                &job.task_key,
                job.claim_generation,
            )
            .map_err(AppError::from)?;
        Ok(match renewed {
            Some(generation) => {
                job.claim_generation = generation;
                true
            }
            None => false,
        })
    }

    fn settle(
        &self,
        job: &DispatchJob,
        status: WorkflowTaskStatus,
        binding_id: Option<&str>,
        error: Option<&str>,
    ) -> AppResult<bool> {
        let settled = self
            .repo
            .settle_claim(
                &job.workflow_id,
                job.stage_index,
                &job.task_key,
                job.claim_generation,
                status,
                binding_id,
                error,
            )
            .map_err(AppError::from)?;
        if !settled {
            warn!(workflow_id = %job.workflow_id, task_key = %job.task_key, ?status, "workflow claim lost before settle");
        }
        Ok(settled)
    }

    /// Resolve tasks left `claimed` (by a crash, or a dispatch that outlived its
    /// claim) in any workflow, active or terminal. Safe to repeat. An error in one
    /// workflow stops only that workflow (reported as incomplete); `Err` means the
    /// claimed rows could not even be listed.
    pub fn recover_claims(
        &self,
        bindings: &TaskBindingService,
        mode: RecoveryMode,
    ) -> AppResult<RecoveryReport> {
        self.recover_claims_at(bindings, Utc::now(), mode)
    }

    pub fn recover_claims_at(
        &self,
        bindings: &TaskBindingService,
        now: DateTime<Utc>,
        mode: RecoveryMode,
    ) -> AppResult<RecoveryReport> {
        let claimed = self.repo.claimed_tasks().map_err(AppError::from)?;
        let mut report = RecoveryReport::default();
        for claim in claimed {
            if report.incomplete.contains(&claim.workflow_id) {
                continue;
            }
            match self.recover_claim(bindings, &claim, now, mode) {
                Ok(false) => {}
                Ok(true) => {
                    if !report.settled.contains(&claim.workflow_id) {
                        report.settled.push(claim.workflow_id.clone());
                    }
                }
                Err(error) => {
                    warn!(workflow_id = %claim.workflow_id, task_key = %claim.task_key, %error, "workflow claim recovery failed; workflow held back");
                    report.incomplete.push(claim.workflow_id.clone());
                }
            }
        }
        Ok(report)
    }

    /// `true` when the task left `claimed`.
    fn recover_claim(
        &self,
        bindings: &TaskBindingService,
        claim: &ClaimedTask,
        now: DateTime<Utc>,
        mode: RecoveryMode,
    ) -> AppResult<bool> {
        let age = match mode {
            RecoveryMode::ExclusiveStartup => ClaimAge::Stale,
            RecoveryMode::Shared => claim_age(claim.claimed_at.as_deref(), now),
        };
        // A recorded receipt is authoritative: that launch may have started, so
        // the claim is adopted or failed, never released, whatever the binding's
        // metadata says now (or if the binding is gone).
        if let Some(binding_id) = &claim.receipt_binding_id {
            let recovery = match bindings.get(binding_id)? {
                Some(binding) => claim_recovery(Some(&binding), age),
                None => ClaimRecovery::Fail(binding_id.clone()),
            };
            return self.apply_recovery(claim, recovery);
        }
        let mut candidates = bindings.find_workflow_receipts(
            WORKFLOW_TASK_METADATA_KEY,
            &claim.workflow_id,
            claim.stage_index,
            &claim.task_key,
            claim.generation,
        )?;
        if candidates.len() > 1 {
            // Never guess: adopting the wrong one or releasing could duplicate the
            // task. The workflow stays held (incomplete) until a human resolves it.
            let ids: Vec<&str> = candidates
                .iter()
                .map(|binding| binding.id.as_str())
                .collect();
            return Err(AppError::from(format!(
                "ambiguous receipts for workflow '{}' task '{}' (stage {}): {ids:?}; \
                 resolve by hand (remove the wrong binding's workflowTask metadata)",
                claim.workflow_id, claim.task_key, claim.stage_index
            )));
        }
        let receipt = candidates.pop();
        if let Some(found) = &receipt {
            // Pin the legacy receipt before settling: if settling fails and the
            // binding's metadata is later replaced, the next pass still knows it.
            let pinned = self
                .repo
                .bind_receipt(
                    &claim.workflow_id,
                    claim.stage_index,
                    &claim.task_key,
                    claim.generation,
                    &found.id,
                )
                .map_err(AppError::from)?;
            if !pinned {
                return Err(AppError::from(format!(
                    "claim of workflow '{}' task '{}' changed while recording its receipt",
                    claim.workflow_id, claim.task_key
                )));
            }
        }
        self.apply_recovery(claim, claim_recovery(receipt.as_ref(), age))
    }

    /// Apply one decision as a compare-and-set on the claim generation.
    fn apply_recovery(&self, claim: &ClaimedTask, recovery: ClaimRecovery) -> AppResult<bool> {
        let (id, stage_index, key) = (&claim.workflow_id, claim.stage_index, &claim.task_key);
        let (status, binding, error) = match &recovery {
            ClaimRecovery::Wait => {
                debug!(workflow_id = %id, stage_index, task_key = %key, "workflow claim still fresh");
                return Ok(false);
            }
            ClaimRecovery::Rearm => {
                warn!(workflow_id = %id, stage_index, task_key = %key, claimed_at = ?claim.claimed_at, "workflow claim time untrusted; restarting its clock");
                self.repo
                    .rearm_claim(id, stage_index, key, claim.generation)
                    .map_err(AppError::from)?;
                return Ok(false);
            }
            ClaimRecovery::Release => (WorkflowTaskStatus::Pending, None, None),
            ClaimRecovery::Adopt(binding_id) => {
                (WorkflowTaskStatus::Running, Some(binding_id.as_str()), None)
            }
            ClaimRecovery::Fail(binding_id) => (
                WorkflowTaskStatus::Failed,
                Some(binding_id.as_str()),
                Some("interrupted during launch"),
            ),
        };
        let settled = self
            .repo
            .settle_claim(
                id,
                stage_index,
                key,
                claim.generation,
                status,
                binding,
                error,
            )
            .map_err(AppError::from)?;
        info!(workflow_id = %id, stage_index, task_key = %key, ?recovery, settled, "workflow claim recovery");
        Ok(settled)
    }
}

#[cfg(test)]
#[path = "workflow_service_tests.rs"]
mod tests;
