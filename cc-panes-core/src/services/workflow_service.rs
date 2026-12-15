//! Staged workflow service (docs/114): persistence + observation + recovery.
//!
//! The service never launches sessions itself. [`WorkflowService::advance`]
//! returns claimed [`DispatchJob`]s; the orchestrator driver dispatches them and
//! reports back through [`WorkflowService::dispatch_succeeded`] /
//! [`WorkflowService::dispatch_failed`].

use crate::models::orchestration_lease::LeaseFence;
use crate::models::task_binding::{TaskBinding, TaskBindingStatus};
use crate::models::workflow::*;
use crate::repository::{ClaimedTask, WorkflowRepository};
use crate::services::session_launch::{
    clean_fenced_launch_epoch, fenced_launch_head, LaunchFence, CREATE_LAUNCH_DEADLINE,
    PASTE_READY_WAIT_TIMEOUT,
};
use crate::services::workflow_engine::{self, TaskRef};
use crate::services::{LeaseService, TaskBindingService};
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

/// Slack on top of [`CREATE_LAUNCH_DEADLINE`] before Shared recovery stops waiting
/// for another epoch's in-flight launch (docs/123 §5.6). One launch may create
/// twice (paste readiness timed out: kill, then create again with the prompt as an
/// argument), so the grace covers a second deadline plus the readiness wait, and
/// 30 s for planning, the post-check and the compensation.
pub const LAUNCH_FENCE_GRACE: std::time::Duration = std::time::Duration::from_secs(
    CREATE_LAUNCH_DEADLINE.as_secs() + PASTE_READY_WAIT_TIMEOUT.as_secs() + 30,
);

/// How long after its receipt another epoch's launch may still be creating a session.
pub fn in_flight_launch_window() -> chrono::Duration {
    chrono::Duration::from_std(CREATE_LAUNCH_DEADLINE + LAUNCH_FENCE_GRACE)
        .unwrap_or(STALE_CLAIM_AGE)
}

/// The orchestration lease as the workflow service uses it (docs/123 §5.6, S4).
///
/// `enforce` is `orchestrator.leaseEnforce`. Off (the desktop default): the lease
/// only feeds `launch_epoch` and logs; every statement and decision is today's.
/// On: the driver runs only while the lease is held, every claim / renewal /
/// receipt / settle is fenced in SQL, launches are checked before and after
/// creating a session, and Shared recovery waits for another epoch's in-flight
/// launch.
#[derive(Clone)]
pub struct WorkflowLease {
    pub service: Arc<LeaseService>,
    pub enforce: bool,
    /// Which startup recovery the host's lease allows (docs/123 §8.4 S8b-4).
    pub startup: LeaseStartup,
}

/// How a host's lease decides the driver's startup recovery mode (docs/123 §5.2,
/// §8.4 S8b-4). Only a lease handed over by a clean release allows
/// [`RecoveryMode::ExclusiveStartup`]; anything else starts [`RecoveryMode::Shared`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseStartup {
    /// The S1 desktop default (`orchestrator.host = desktop`). Without `leaseEnforce`
    /// the desktop's single-instance assumption stands (today's behaviour). With it,
    /// exclusive only if the grant that opened the holding the driver starts under
    /// was clean ([`LeaseService::holding_allows_exclusive_startup`], read when the
    /// startup recovery actually runs).
    SingleInstance,
    /// A route B hosting term (desktop `auto` term; the daemon term in S9): the
    /// desktop and the daemon take turns, so being one process never implies being
    /// alone. Exclusive only when the term's grant was clean, enforcing or not.
    Term { exclusive_startup: bool },
}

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
    /// Lease epoch of the host that claimed the job (docs/123 §5.6, S4), as cached
    /// by its [`LeaseService`] at claim time. `None` without a lease. With
    /// `leaseEnforce` on the claim itself was fenced on this epoch, so it was real.
    pub lease_epoch: Option<i64>,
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
    /// Receipt binding failed by a fenced launch (S4): its launcher proved no
    /// session survives, so the task can be dispatched again.
    ReleaseFenced(String),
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

/// A receipt binding that a fenced launch failed cleanly (S4) and that never got
/// a session: its launcher created nothing, or killed what it created and saw it
/// exit. The evidence must be the canonical clean head (never the unclean one, never
/// the marker somewhere in free text) and carry the epoch recorded with this very
/// receipt (`launch_epoch`, written by the generation CAS that bound it), and the
/// child must carry the matching structured ownership (`launchFenced`, same
/// epoch) written atomically with Failed. Only consulted with `leaseEnforce` on.
pub fn fenced_without_session(binding: &TaskBinding, launch_epoch: Option<i64>) -> bool {
    let Some(launch_epoch) = launch_epoch else {
        return false;
    };
    binding.status == TaskBindingStatus::Failed
        && binding.session_id.as_deref().is_none_or(str::is_empty)
        && binding
            .completion_summary
            .as_deref()
            .and_then(clean_fenced_launch_epoch)
            == Some(launch_epoch)
        && recorded_recovery(binding) == Some((RecoveryReason::LaunchFenced.as_str(), launch_epoch))
}

/// The structured recovery ownership recorded on a child:
/// `(reason, leaseEpoch)` from `workflowTask.recovery` (S4 review round 3: the
/// clean-redispatch rule needs it, not only the summary).
fn recorded_recovery(binding: &TaskBinding) -> Option<(&str, i64)> {
    let recovery = binding
        .metadata
        .as_ref()?
        .get(WORKFLOW_TASK_METADATA_KEY)?
        .get(RECOVERY_METADATA_KEY)?;
    Some((
        recovery.get("reason")?.as_str()?,
        recovery.get("leaseEpoch")?.as_i64()?,
    ))
}

/// The lease epoch a modern (S4, enforcing) dispatch stamped on its child binding
/// before trying to bind it as the receipt (see [`WorkflowService::receipt_metadata`]).
/// Legacy children have none.
fn stamped_lease_epoch(binding: &TaskBinding) -> Option<i64> {
    binding
        .metadata
        .as_ref()?
        .get(WORKFLOW_TASK_METADATA_KEY)?
        .get(RECEIPT_LEASE_EPOCH_KEY)?
        .as_i64()
}

/// Head of the summary recovery writes on an orphan child (MUST-FIX 3).
pub const UNCOMMITTED_RECEIPT_SUMMARY: &str = "workflow receipt never committed";

/// Metadata key (inside `workflowTask`) recording that the child's task belongs
/// to workflow recovery: `{"reason": .., "leaseEpoch": ..}` (S4 review round 2).
pub const RECOVERY_METADATA_KEY: &str = "recovery";

/// Why a stamped child was handed to workflow recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryReason {
    /// Its receipt CAS lost (or never ran): it never launched.
    ReceiptNotCommitted,
    /// Its fenced launch was compensated with a confirmed exit.
    LaunchFenced,
    /// Its fenced launch could not confirm the worker died.
    LaunchFencedUnclean,
}

impl RecoveryReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RecoveryReason::ReceiptNotCommitted => "receiptNotCommitted",
            RecoveryReason::LaunchFenced => "launchFenced",
            RecoveryReason::LaunchFencedUnclean => "launchFencedUnclean",
        }
    }

    /// The reason a failed dispatch of a stamped child records: a lost receipt
    /// (`receipt_lost`), or a fenced launch recognised by its canonical head.
    pub fn of_failed_dispatch(receipt_lost: bool, error: &str) -> Option<Self> {
        if receipt_lost {
            return Some(RecoveryReason::ReceiptNotCommitted);
        }
        match fenced_launch_head(error) {
            Some((_, true)) => Some(RecoveryReason::LaunchFenced),
            Some((_, false)) => Some(RecoveryReason::LaunchFencedUnclean),
            None => None,
        }
    }
}

/// Binding patch (for [`TaskBindingService::update_patch`]: metadata is merged
/// under `metadata`; callers may add `status` / `completionSummary`) that hands a stamped
/// child to workflow recovery, or `None` when `metadata` carries no lease-epoch
/// stamp (unenforced / legacy dispatch: nothing changes, as on dev).
pub fn recovery_metadata_patch(metadata: Option<&Value>, reason: RecoveryReason) -> Option<Value> {
    let epoch = metadata?
        .get(WORKFLOW_TASK_METADATA_KEY)?
        .get(RECEIPT_LEASE_EPOCH_KEY)?
        .as_i64()?;
    Some(
        json!({ "metadata": { WORKFLOW_TASK_METADATA_KEY: { RECOVERY_METADATA_KEY: {
            "reason": reason.as_str(),
            "leaseEpoch": epoch,
        }}}}),
    )
}

/// Attempts at the atomic "Failed + ownership" write of a stamped child.
pub const WORKFLOW_CHILD_MARK_ATTEMPTS: u32 = 3;

/// How [`record_failed_workflow_child`] left the child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailedChildMark {
    /// Unstamped or an ordinary failure: marked exactly as before S4.
    Plain,
    /// Failed and handed to recovery in one write.
    Owned(RecoveryReason),
    /// Stamped and recovery-owned, but the atomic write kept failing: left
    /// unmarked on purpose (fail closed). Recovery settles it without a clean
    /// redispatch: a sessionless receipt that is not cleanly fenced fails the task;
    /// a receiptless claim is released and the orphan marked by recovery itself.
    LeftUnmarked(RecoveryReason),
}

/// Mark a workflow child whose dispatch failed (docs/123 S4 review round 3).
/// A stamped child that belongs to recovery (`receipt_lost` = a real CAS loss,
/// or a canonical fenced-launch error) is **never** published Failed without its
/// ownership marker: `write_owned` gets the one atomic patch (status, summary,
/// `workflowTask.recovery`) up to [`WORKFLOW_CHILD_MARK_ATTEMPTS`] times and there
/// is no status-only fallback. Everything else goes to `write_plain` (dev's mark).
pub fn record_failed_workflow_child(
    metadata: Option<&Value>,
    error: &str,
    summary: &str,
    receipt_lost: bool,
    mut write_owned: impl FnMut(&Value) -> AppResult<()>,
    write_plain: impl FnOnce(),
) -> FailedChildMark {
    let Some((reason, mut patch)) = RecoveryReason::of_failed_dispatch(receipt_lost, error)
        .and_then(|reason| Some((reason, recovery_metadata_patch(metadata, reason)?)))
    else {
        write_plain();
        return FailedChildMark::Plain;
    };
    patch["status"] = json!("failed");
    patch["completionSummary"] = json!(summary);
    for attempt in 1..=WORKFLOW_CHILD_MARK_ATTEMPTS {
        match write_owned(&patch) {
            Ok(()) => return FailedChildMark::Owned(reason),
            Err(error) => {
                warn!(attempt, %error, "could not hand the workflow child to recovery")
            }
        }
    }
    warn!(
        ?reason,
        "workflow child left unmarked (fail closed); recovery settles it without a redispatch"
    );
    FailedChildMark::LeftUnmarked(reason)
}

/// A workflow child whose failure belongs to workflow recovery, not to a manual
/// retry (S4 review SHOULD-FIX 6, round 2): it was dispatched under an enforced
/// lease (stamped `leaseEpoch`), never got a session, and recovery ownership was
/// recorded on it (`workflowTask.recovery`). Summary text alone never counts, and
/// an unstamped child (lease enforcement off) retries exactly as before.
pub fn is_workflow_recovery_owned(binding: &TaskBinding) -> bool {
    let Some(pointer) = binding
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(WORKFLOW_TASK_METADATA_KEY))
    else {
        return false;
    };
    pointer
        .get(RECEIPT_LEASE_EPOCH_KEY)
        .is_some_and(Value::is_i64)
        && pointer
            .get(RECOVERY_METADATA_KEY)
            .is_some_and(Value::is_object)
        && binding.session_id.as_deref().is_none_or(str::is_empty)
}

/// Metadata key (inside `workflowTask`) for the dispatching host's lease epoch.
pub const RECEIPT_LEASE_EPOCH_KEY: &str = "leaseEpoch";

/// Shared recovery's S4 rule (docs/123 §5.6): a receipt without a session whose
/// launch was recorded under another lease epoch, less than
/// [`in_flight_launch_window`] ago, may still be creating its session; its own
/// post-check will kill it if the lease moved. Wait instead of failing. Anything
/// unknown (no epoch, no current epoch, unparsable or far-future time) keeps the
/// old rule.
pub fn launch_may_be_in_flight(
    launch_epoch: Option<i64>,
    launch_started_at: Option<&str>,
    current_epoch: Option<i64>,
    now: DateTime<Utc>,
) -> bool {
    let (Some(launch_epoch), Some(current_epoch)) = (launch_epoch, current_epoch) else {
        return false;
    };
    if launch_epoch == current_epoch {
        return false;
    }
    let Some(Ok(started)) = launch_started_at.map(DateTime::parse_from_rfc3339) else {
        return false;
    };
    let started = started.with_timezone(&Utc);
    started <= now + CLAIM_CLOCK_SKEW && now - started < in_flight_launch_window()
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
    lease: parking_lot::RwLock<Option<WorkflowLease>>,
    /// A route B daemon must pause the driver while any desktop lacks lease support.
    drive_guard: parking_lot::RwLock<Option<Arc<dyn Fn() -> bool + Send + Sync>>>,
    /// Wakes the driver for an immediate pass (S8b-4: the lease was just acquired).
    kick: Arc<tokio::sync::Notify>,
    /// Test seam: runs once right before the next progress save (a concurrent writer).
    #[cfg(test)]
    before_save: parking_lot::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl WorkflowService {
    pub fn writer(&self) -> &crate::repository::OrchestrationWriter {
        &self.repo.writer
    }

    pub fn new(repo: Arc<WorkflowRepository>) -> Self {
        Self {
            repo,
            waker: parking_lot::RwLock::new(None),
            lease: parking_lot::RwLock::new(None),
            drive_guard: parking_lot::RwLock::new(None),
            kick: Arc::new(tokio::sync::Notify::new()),
            #[cfg(test)]
            before_save: parking_lot::Mutex::new(None),
        }
    }

    /// The driver installs this to be woken when a workflow may advance.
    pub fn set_waker(&self, waker: Waker) {
        *self.waker.write() = Some(waker);
    }

    /// The host installs its orchestration lease (docs/123 §5.6, S4) before
    /// starting the driver. Without one nothing is fenced. An enforcing lease kicks
    /// the driver whenever its heartbeat acquires it (S8b-4), so a driver waiting
    /// for the lease does not sit out a whole safety tick.
    pub fn set_lease(&self, lease: Option<WorkflowLease>) {
        if let Some(lease) = lease.as_ref().filter(|lease| lease.enforce) {
            let kick = self.kick.clone();
            lease
                .service
                .set_on_acquired(Some(Arc::new(move || kick.notify_one())));
        }
        *self.lease.write() = lease;
    }

    /// Wake the driver for one pass now (as a safety tick would). A kick with no
    /// driver waiting is kept until the driver next waits.
    pub fn kick(&self) {
        self.kick.notify_one();
    }

    /// Resolves on the next [`Self::kick`].
    pub fn kicked(&self) -> tokio::sync::futures::Notified<'_> {
        self.kick.notified()
    }

    pub fn lease(&self) -> Option<WorkflowLease> {
        self.lease.read().clone()
    }

    fn enforced_lease(&self) -> Option<WorkflowLease> {
        self.lease().filter(|lease| lease.enforce)
    }

    /// The fence SQL must carry for this process's writes right now: `Ok(None)`
    /// when not enforcing; `Err(())` when enforcing without holding the lease.
    fn current_write_fence(&self) -> Result<Option<LeaseFence>, ()> {
        match self.enforced_lease() {
            None => Ok(None),
            Some(lease) => lease.service.fence().map(Some).ok_or(()),
        }
    }

    /// The fence a job's writes carry: the epoch it was claimed under, with this
    /// process's owner id. `Err(())` when enforcing and the job has no epoch.
    fn job_write_fence(&self, job: &DispatchJob) -> Result<Option<LeaseFence>, ()> {
        let Some(lease) = self.enforced_lease() else {
            return Ok(None);
        };
        let epoch = job.lease_epoch.ok_or(())?;
        Ok(Some(LeaseFence {
            epoch,
            owner_id: lease.service.owner().id.clone(),
        }))
    }

    /// The fence a launch of `job` carries into the launch pipeline (checked before
    /// and after creating the session, and recorded with the receipt). `None`
    /// without a lease or without an epoch.
    pub fn launch_fence(&self, job: &DispatchJob) -> Option<LaunchFence> {
        let lease = self.lease()?;
        let epoch = job.lease_epoch?;
        Some(LaunchFence::new(
            lease.service.clone(),
            LeaseFence {
                epoch,
                owner_id: lease.service.owner().id.clone(),
            },
            lease.enforce,
        ))
    }

    /// [`DispatchJob::receipt_metadata`], plus — when enforcing — the job's lease
    /// epoch, so recovery can tell a modern child whose receipt was never committed
    /// (it never launched) from a genuine legacy receipt (S4 review, MUST-FIX 3).
    pub fn receipt_metadata(&self, job: &DispatchJob) -> Value {
        let mut metadata = job.receipt_metadata();
        if let (Some(_), Some(epoch)) = (self.enforced_lease(), job.lease_epoch) {
            metadata[WORKFLOW_TASK_METADATA_KEY][RECEIPT_LEASE_EPOCH_KEY] = json!(epoch);
        }
        metadata
    }

    /// S4 review round 4: a stamped child whose own claim (same workflow task and
    /// generation) is still `claimed` with no receipt must not be retried by hand:
    /// the claim may yet be released and re-dispatched by recovery. `false` for an
    /// unstamped child (enforcement off: dev's retry), a malformed pointer, or once
    /// the claim was settled, released or re-claimed.
    pub fn retry_blocked_by_outstanding_claim(&self, binding: &TaskBinding) -> AppResult<bool> {
        let Some(pointer) = binding
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get(WORKFLOW_TASK_METADATA_KEY))
        else {
            return Ok(false);
        };
        if stamped_lease_epoch(binding).is_none() {
            return Ok(false);
        }
        let (Some(id), Some(stage_index), Some(key), Some(generation)) = (
            pointer.get("workflowId").and_then(Value::as_str),
            pointer
                .get("stageIndex")
                .and_then(Value::as_u64)
                .and_then(|index| u32::try_from(index).ok()),
            pointer.get("taskKey").and_then(Value::as_str),
            pointer.get("claimGeneration").and_then(Value::as_i64),
        ) else {
            return Ok(false);
        };
        self.repo
            .claim_is_outstanding_without_receipt(id, stage_index, key, generation)
            .map_err(AppError::from)
    }

    /// Install a host-specific readiness check before starting the driver.
    pub fn set_drive_guard(&self, check: Arc<dyn Fn() -> bool + Send + Sync>) {
        *self.drive_guard.write() = Some(check);
    }

    /// In addition to the cached fence, a daemon checks its live desktop membership.
    pub fn may_drive(&self) -> bool {
        if self
            .drive_guard
            .read()
            .as_ref()
            .is_some_and(|check| !check())
        {
            return false;
        }
        match self.enforced_lease() {
            None => true,
            Some(lease) => lease.service.fence().is_some(),
        }
    }

    /// The startup recovery mode to use (docs/123 §5.2, §8.4 S8b-4): `requested`
    /// only when the lease allows exclusive startup (see [`LeaseStartup`]), else
    /// `Shared`. Without a lease, or for the S1 desktop without enforcement,
    /// `requested` as before.
    pub fn startup_recovery_mode(&self, requested: RecoveryMode) -> RecoveryMode {
        let Some(lease) = self.lease() else {
            return requested;
        };
        let exclusive = match lease.startup {
            LeaseStartup::SingleInstance if !lease.enforce => true,
            LeaseStartup::SingleInstance => lease.service.holding_allows_exclusive_startup(),
            LeaseStartup::Term { exclusive_startup } => exclusive_startup,
        };
        if exclusive {
            requested
        } else {
            RecoveryMode::Shared
        }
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

    pub fn pending_approvals(&self) -> AppResult<Vec<PendingWorkflowApproval>> {
        self.repo.pending_approvals().map_err(AppError::from)
    }

    /// Apply the ordinary engine rules to an exact remote snapshot, under the
    /// current lease. None = stale/unauthorized, Some(false) = same receipt.
    /// The final authorization check must not call back into the database.
    pub fn approve_current_stage(
        &self,
        target: &WorkflowApprovalTarget,
        fence: &LeaseFence,
        via: &str,
        authorized: impl FnOnce() -> bool,
    ) -> AppResult<Option<bool>> {
        let changed = self
            .repo
            .approve_current(target, fence, via, |workflow, at| {
                self.may_drive()
                    && self
                        .lease()
                        .and_then(|lease| lease.service.fence())
                        .as_ref()
                        == Some(fence)
                    && authorized()
                    && workflow_engine::approve(
                        workflow,
                        &StageSelector::Index(target.stage_index),
                        via,
                        at,
                    )
                    .is_ok()
            })
            .map_err(AppError::from)?;
        if changed == Some(true) {
            info!(workflow_id = %target.workflow_id, stage_index = target.stage_index, via, "workflow stage approved");
            self.wake(&target.workflow_id);
        }
        Ok(changed)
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
        let lease = self.lease();
        let cached = lease.as_ref().and_then(|lease| lease.service.fence());
        let fence = match &lease {
            Some(lease) if lease.enforce => match &cached {
                Some(fence) => Some(fence),
                None => {
                    warn!(workflow_id = %workflow.id, task_key = %picked.task_key, "orchestration lease not held; not claiming");
                    return Ok(None);
                }
            },
            _ => None,
        };
        let Some(claim_generation) = self
            .repo
            .claim_task_fenced(&workflow.id, picked.stage_index, &picked.task_key, fence)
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
            lease_epoch: cached.map(|fence| fence.epoch),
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
    /// (or another receipt was recorded, or `fence` enforces a lease that moved),
    /// so do not launch. `fence` is the launch's [`LaunchFence`]: its epoch is
    /// recorded with the receipt (V54) and, when enforcing, fences the write.
    pub fn bind_receipt(
        &self,
        metadata: &Value,
        binding_id: &str,
        fence: Option<&LaunchFence>,
    ) -> AppResult<Option<bool>> {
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
        let write_fence = fence
            .filter(|fence| fence.enforce())
            .map(LaunchFence::fence);
        self.repo
            .bind_receipt_fenced(
                id,
                stage_index,
                key,
                generation,
                binding_id,
                fence.map(LaunchFence::epoch),
                write_fence,
            )
            .map(Some)
            .map_err(AppError::from)
    }

    /// Re-check and renew the job's claim right before launching it. `false`
    /// means the claim was released or re-claimed meanwhile (or, when enforcing,
    /// the lease it was claimed under moved): do not launch.
    pub fn renew_claim(&self, job: &mut DispatchJob) -> AppResult<bool> {
        let Ok(fence) = self.job_write_fence(job) else {
            return Ok(false);
        };
        let renewed = self
            .repo
            .refresh_claim_fenced(
                &job.workflow_id,
                job.stage_index,
                &job.task_key,
                job.claim_generation,
                fence.as_ref(),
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
        let Ok(fence) = self.job_write_fence(job) else {
            warn!(workflow_id = %job.workflow_id, task_key = %job.task_key, ?status, "workflow job has no lease epoch; settle fenced");
            return Ok(false);
        };
        let settled = self
            .repo
            .settle_claim_fenced(
                &job.workflow_id,
                job.stage_index,
                &job.task_key,
                job.claim_generation,
                status,
                binding_id,
                error,
                fence.as_ref(),
            )
            .map_err(AppError::from)?;
        if !settled {
            // With enforcement this is also how a lost lease shows up: the fenced
            // settle does not land, and the new holder's recovery decides.
            warn!(workflow_id = %job.workflow_id, task_key = %job.task_key, ?status, fenced = fence.is_some(), "workflow claim lost (or fenced) before settle");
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
            let enforcing = self.enforced_lease().is_some();
            let recovery = match bindings.get(binding_id)? {
                Some(binding)
                    if enforcing && fenced_without_session(&binding, claim.launch_epoch) =>
                {
                    ClaimRecovery::ReleaseFenced(binding.id.clone())
                }
                Some(binding) => claim_recovery(Some(&binding), age),
                None => ClaimRecovery::Fail(binding_id.clone()),
            };
            let recovery = self.wait_for_in_flight_launch(claim, recovery, now, mode);
            return self.apply_recovery(claim, recovery, Some(binding_id.as_str()));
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
            if let Some(settled) = self.uncommitted_modern_receipt(bindings, claim, found, age) {
                return settled;
            }
        }
        if let Some(found) = &receipt {
            // Pin the legacy receipt before settling: if settling fails and the
            // binding's metadata is later replaced, the next pass still knows it.
            let Ok(fence) = self.current_write_fence() else {
                return Err(AppError::from(
                    "orchestration lease not held; legacy receipt not pinned",
                ));
            };
            let pinned = self
                .repo
                .bind_receipt_fenced(
                    &claim.workflow_id,
                    claim.stage_index,
                    &claim.task_key,
                    claim.generation,
                    &found.id,
                    None,
                    fence.as_ref(),
                )
                .map_err(AppError::from)?;
            if !pinned {
                return Err(AppError::from(format!(
                    "claim of workflow '{}' task '{}' changed while recording its receipt",
                    claim.workflow_id, claim.task_key
                )));
            }
        }
        let expected = receipt.as_ref().map(|found| found.id.as_str());
        self.apply_recovery(claim, claim_recovery(receipt.as_ref(), age), expected)
    }

    /// S4 review MUST-FIX 3, enforcing only. `found` matched the claim by metadata
    /// but was never bound as its receipt, and it carries a dispatching lease epoch:
    /// a modern dispatch writes the receipt *before* starting a session, so it never
    /// launched (unless it has a session, which the legacy path keeps handling).
    /// - stamped under another epoch: that host can no longer commit its fenced bind.
    ///   Release the claim and fail the orphan child **in one transaction**, and
    ///   only if the claim is still this generation, still receiptless, and our
    ///   fence still holds (round 2: a stale reader must change nothing);
    /// - stamped under our epoch: our own dispatch may still bind it; decide as if
    ///   there were no receipt (age rule), without pinning it.
    ///
    /// `None`: not such a child. `Some(Ok(settled))`: decided here.
    fn uncommitted_modern_receipt(
        &self,
        bindings: &TaskBindingService,
        claim: &ClaimedTask,
        found: &TaskBinding,
        age: ClaimAge,
    ) -> Option<AppResult<bool>> {
        let lease = self.enforced_lease()?;
        let stamped = stamped_lease_epoch(found)?;
        if found.session_id.as_deref().is_some_and(|s| !s.is_empty()) {
            return None;
        }
        let Some(fence) = lease.service.fence() else {
            warn!(workflow_id = %claim.workflow_id, task_key = %claim.task_key, "orchestration lease not held; recovery settles nothing");
            return Some(Ok(false));
        };
        if fence.epoch == stamped {
            return Some(self.apply_recovery(claim, claim_recovery(None, age), None));
        }
        let (id, stage_index, key, generation) = (
            claim.workflow_id.as_str(),
            claim.stage_index,
            claim.task_key.as_str(),
            claim.generation,
        );
        let released = bindings.patch_if_guard(
            &found.id,
            |conn| {
                WorkflowRepository::release_receiptless_on(
                    conn, id, stage_index, key, generation, &fence,
                )
                .map_err(AppError::from)
            },
            |child| {
                if child.session_id.as_deref().is_some_and(|s| !s.is_empty()) {
                    return None;
                }
                let mut patch = recovery_metadata_patch(
                    child.metadata.as_ref(),
                    RecoveryReason::ReceiptNotCommitted,
                )?;
                if !matches!(
                    child.status,
                    TaskBindingStatus::Completed | TaskBindingStatus::Failed
                ) {
                    patch["status"] = json!("failed");
                    patch["completionSummary"] = json!(format!(
                        "{UNCOMMITTED_RECEIPT_SUMMARY} (dispatched under lease epoch {stamped}); task released"
                    ));
                }
                Some(patch)
            },
        );
        info!(workflow_id = %id, stage_index, task_key = %key, binding_id = %found.id, stamped, current = fence.epoch, ?released, "child of another epoch never committed its receipt; release + orphan");
        Some(released)
    }

    /// S4 (docs/123 §5.6), Shared mode with enforcement only: turn a `Fail` into a
    /// `Wait` while another epoch's launch may still be creating its session.
    fn wait_for_in_flight_launch(
        &self,
        claim: &ClaimedTask,
        recovery: ClaimRecovery,
        now: DateTime<Utc>,
        mode: RecoveryMode,
    ) -> ClaimRecovery {
        if mode != RecoveryMode::Shared || !matches!(recovery, ClaimRecovery::Fail(_)) {
            return recovery;
        }
        let Some(lease) = self.enforced_lease() else {
            return recovery;
        };
        let current_epoch = lease.service.fence().map(|fence| fence.epoch);
        if launch_may_be_in_flight(
            claim.launch_epoch,
            claim.launch_started_at.as_deref(),
            current_epoch,
            now,
        ) {
            info!(workflow_id = %claim.workflow_id, task_key = %claim.task_key, launch_epoch = ?claim.launch_epoch, ?current_epoch, launch_started_at = ?claim.launch_started_at, "receipt without session from another epoch; waiting for its launch to settle");
            ClaimRecovery::Wait
        } else {
            recovery
        }
    }

    /// Apply one decision as a compare-and-set on the claim generation.
    /// `expected_receipt`: the receipt the decision was made on (`None` = none);
    /// the settle only lands while the claim still has exactly that receipt.
    fn apply_recovery(
        &self,
        claim: &ClaimedTask,
        recovery: ClaimRecovery,
        expected_receipt: Option<&str>,
    ) -> AppResult<bool> {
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
            ClaimRecovery::Release | ClaimRecovery::ReleaseFenced(_) => {
                (WorkflowTaskStatus::Pending, None, None)
            }
            ClaimRecovery::Adopt(binding_id) => {
                (WorkflowTaskStatus::Running, Some(binding_id.as_str()), None)
            }
            ClaimRecovery::Fail(binding_id) => (
                WorkflowTaskStatus::Failed,
                Some(binding_id.as_str()),
                Some("interrupted during launch"),
            ),
        };
        let Ok(fence) = self.current_write_fence() else {
            warn!(workflow_id = %id, stage_index, task_key = %key, ?recovery, "orchestration lease not held; recovery settles nothing");
            return Ok(false);
        };
        let settled = self
            .repo
            .settle_recovered_claim_fenced(
                id,
                stage_index,
                key,
                claim.generation,
                status,
                binding,
                error,
                expected_receipt,
                fence.as_ref(),
            )
            .map_err(AppError::from)?;
        info!(workflow_id = %id, stage_index, task_key = %key, ?recovery, settled, "workflow claim recovery");
        Ok(settled)
    }
}

#[cfg(test)]
#[path = "workflow_service_tests.rs"]
mod tests;
