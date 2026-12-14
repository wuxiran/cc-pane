//! Staged workflow service (docs/114): persistence + observation + recovery.
//!
//! The service never launches sessions itself. [`WorkflowService::advance`]
//! returns claimed [`DispatchJob`]s; the orchestrator driver dispatches them and
//! reports back through [`WorkflowService::dispatch_succeeded`] /
//! [`WorkflowService::dispatch_failed`].

use crate::models::task_binding::{TaskBinding, TaskBindingQuery, TaskBindingStatus};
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

/// A claim with no receipt is released (re-dispatched) only after it has been
/// neither taken nor renewed for this long. The driver renews a claim right before
/// each launch, so this bounds one launch (worst case ~50 s), not a whole batch.
pub const STALE_CLAIM_AGE: chrono::Duration = chrono::Duration::minutes(10);
/// How far in the future a claim token may be before it is distrusted (clock skew
/// between processes sharing the database).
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
    pub claim_token: String,
}

impl DispatchJob {
    /// Metadata to put on the child binding so recovery can find it.
    pub fn receipt_metadata(&self) -> Value {
        json!({ WORKFLOW_TASK_METADATA_KEY: {
            "workflowId": self.workflow_id,
            "stageIndex": self.stage_index,
            "taskKey": self.task_key,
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
    /// No receipt and the claim token cannot be trusted as a time: restart its
    /// clock (new token) so it becomes releasable after [`STALE_CLAIM_AGE`].
    Rearm,
}

/// How old a claim is, judged from its token (docs/121 3.1b timestamp policy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimAge {
    /// Taken or renewed less than [`STALE_CLAIM_AGE`] ago (or slightly in the future).
    Fresh,
    Stale,
    /// Malformed, or more than [`CLAIM_CLOCK_SKEW`] in the future.
    Untrusted,
}

pub fn claim_age(token: &str, now: DateTime<Utc>) -> ClaimAge {
    let Ok(taken) = DateTime::parse_from_rfc3339(token) else {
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

fn is_receipt_for(binding: &TaskBinding, workflow_id: &str, stage_index: u32, key: &str) -> bool {
    let Some(pointer) = binding
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(WORKFLOW_TASK_METADATA_KEY))
    else {
        return false;
    };
    pointer.get("workflowId").and_then(Value::as_str) == Some(workflow_id)
        && pointer.get("stageIndex").and_then(Value::as_u64) == Some(u64::from(stage_index))
        && pointer.get("taskKey").and_then(Value::as_str) == Some(key)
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
}

impl WorkflowService {
    pub fn new(repo: Arc<WorkflowRepository>) -> Self {
        Self {
            repo,
            waker: parking_lot::RwLock::new(None),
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

    /// Observe children, reduce, persist and claim what may start now.
    pub fn advance(
        &self,
        id: &str,
        bindings: &TaskBindingService,
    ) -> AppResult<Option<AdvanceOutcome>> {
        let Some(workflow) = self.get(id)? else {
            return Ok(None);
        };
        if workflow.status.is_terminal() {
            return Ok(Some(AdvanceOutcome {
                workflow,
                jobs: Vec::new(),
                entered_approval: None,
                changed: false,
            }));
        }
        if bindings.get(id)?.is_none() {
            return self.fail_orphan(workflow).map(Some);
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
        if changed {
            self.repo
                .save_progress(&reduction.workflow)
                .map_err(AppError::from)?;
        }
        let mut jobs = Vec::new();
        for picked in &reduction.dispatch {
            if let Some(job) = self.claim(&reduction.workflow, picked)? {
                jobs.push(job);
            }
        }
        Ok(Some(AdvanceOutcome {
            workflow: reduction.workflow,
            jobs,
            entered_approval: reduction.entered_approval,
            changed,
        }))
    }

    fn claim(&self, workflow: &Workflow, picked: &TaskRef) -> AppResult<Option<DispatchJob>> {
        let Some(claim_token) = self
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
            claim_token,
        }))
    }

    fn fail_orphan(&self, mut workflow: Workflow) -> AppResult<AdvanceOutcome> {
        warn!(workflow_id = %workflow.id, "workflow parent binding deleted; failing workflow");
        workflow.status = WorkflowStatus::Failed;
        if let Some(stage) = workflow
            .stages
            .iter_mut()
            .find(|stage| stage.status != WorkflowStageStatus::Done)
        {
            stage.status = WorkflowStageStatus::Failed;
            stage.error = Some("parent binding deleted".into());
        }
        self.repo.save_progress(&workflow).map_err(AppError::from)?;
        Ok(AdvanceOutcome {
            workflow,
            jobs: Vec::new(),
            entered_approval: None,
            changed: true,
        })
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

    /// Re-check and renew the job's claim right before launching it. `false`
    /// means the claim was released or re-claimed meanwhile: do not launch.
    pub fn renew_claim(&self, job: &mut DispatchJob) -> AppResult<bool> {
        let renewed = self
            .repo
            .refresh_claim(
                &job.workflow_id,
                job.stage_index,
                &job.task_key,
                &job.claim_token,
            )
            .map_err(AppError::from)?;
        Ok(match renewed {
            Some(token) => {
                job.claim_token = token;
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
                &job.claim_token,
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
    /// claim) in any workflow, active or terminal. Safe to repeat; the driver runs
    /// it before its first dispatch and on every safety tick. Returns the ids of
    /// workflows whose tasks were settled.
    pub fn recover_claims(&self, bindings: &TaskBindingService) -> AppResult<Vec<String>> {
        self.recover_claims_at(bindings, Utc::now())
    }

    pub fn recover_claims_at(
        &self,
        bindings: &TaskBindingService,
        now: DateTime<Utc>,
    ) -> AppResult<Vec<String>> {
        let claimed = self.repo.claimed_tasks().map_err(AppError::from)?;
        let mut children: HashMap<String, Vec<TaskBinding>> = HashMap::new();
        let mut touched: Vec<String> = Vec::new();
        for claim in claimed {
            if !children.contains_key(&claim.workflow_id) {
                let found = children_of(bindings, &claim.workflow_id)?;
                children.insert(claim.workflow_id.clone(), found);
            }
            let receipt = children[&claim.workflow_id].iter().find(|child| {
                is_receipt_for(
                    child,
                    &claim.workflow_id,
                    claim.stage_index,
                    &claim.task_key,
                )
            });
            let recovery = claim_recovery(receipt, claim_age(&claim.token, now));
            if self.apply_recovery(&claim, recovery)? && !touched.contains(&claim.workflow_id) {
                touched.push(claim.workflow_id.clone());
            }
        }
        Ok(touched)
    }

    /// Apply one decision as a compare-and-set on the claim token. `true` when the
    /// task left `claimed`.
    fn apply_recovery(&self, claim: &ClaimedTask, recovery: ClaimRecovery) -> AppResult<bool> {
        let (id, stage_index, key) = (&claim.workflow_id, claim.stage_index, &claim.task_key);
        let (status, binding, error) = match &recovery {
            ClaimRecovery::Wait => {
                debug!(workflow_id = %id, stage_index, task_key = %key, "workflow claim still fresh");
                return Ok(false);
            }
            ClaimRecovery::Rearm => {
                warn!(workflow_id = %id, stage_index, task_key = %key, token = %claim.token, "workflow claim token untrusted; restarting its clock");
                self.repo
                    .refresh_claim(id, stage_index, key, &claim.token)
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
            .settle_claim(id, stage_index, key, &claim.token, status, binding, error)
            .map_err(AppError::from)?;
        info!(workflow_id = %id, stage_index, task_key = %key, ?recovery, settled, "workflow claim recovery");
        Ok(settled)
    }
}

fn children_of(bindings: &TaskBindingService, parent_id: &str) -> AppResult<Vec<TaskBinding>> {
    let mut children = Vec::new();
    let mut offset = 0u32;
    loop {
        let page = bindings.query(TaskBindingQuery {
            parent_id: Some(parent_id.to_string()),
            limit: Some(200),
            offset: Some(offset),
            ..Default::default()
        })?;
        offset += page.items.len() as u32;
        let more = page.has_more && !page.items.is_empty();
        children.extend(page.items);
        if !more {
            return Ok(children);
        }
    }
}

#[cfg(test)]
#[path = "workflow_service_tests.rs"]
mod tests;
