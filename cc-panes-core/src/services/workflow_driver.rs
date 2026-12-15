//! Staged workflow driver (docs/114, docs/121 §3.1): ports.
//!
//! The driver consumes [`WorkflowService::advance`] outcomes and talks to the
//! outside world only through three ports, so it can run in any host process:
//! [`WorkflowDispatcher`] launches a claimed job, [`WorkflowNotifier`] asks a
//! human to approve a stage, and [`EventEmitter`] tells UIs that a workflow
//! changed.
use crate::events::EventEmitter;
use crate::models::task_binding::{TaskBindingStatus, UpdateTaskBindingRequest};
use crate::models::workflow::{Workflow, WorkflowStatus};
use crate::services::{DispatchJob, RecoveryMode, TaskBindingService, WorkflowService};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tracing::{info, warn};

/// Event sent when a workflow's persisted state changed; payload `{"id": <workflowId>}`.
/// Frontend contract: the value must not change.
pub const WORKFLOW_CHANGED_EVENT: &str = "workflow-changed";
const SAFETY_TICK: std::time::Duration = std::time::Duration::from_secs(60);
pub const WORKFLOW_OWNED_KEY: &str = "workflowOwned";

/// A dispatcher's refusal before anything was created because its host is
/// draining or handing over (docs/123 §3.3). The claim is left to recovery.
pub const DISPATCH_REFUSED_HANDOVER: &str = "ORCHESTRATOR_HANDOVER";

/// A failed dispatch that must not settle the task `Failed`: a handover refusal
/// (nothing created) or a cleanly fenced launch (no session survives). Both leave
/// the claim for recovery, which releases and re-dispatches it.
pub fn dispatch_left_for_recovery(error: &str) -> bool {
    error == DISPATCH_REFUSED_HANDOVER
        || crate::services::session_launch::clean_fenced_launch_epoch(error).is_some()
}

/// Result of one dispatch: the receipt binding id, or the reason recorded on the task.
pub type DispatchFuture<'a> = Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;

/// Launches one claimed job as a child TaskBinding under the workflow.
///
/// Contract (docs/121 3.1b): after creating the child binding (with
/// [`DispatchJob::receipt_metadata`]) and before starting any session, the
/// dispatcher records it with [`WorkflowService::bind_receipt`] and does not
/// launch if that returns `Some(false)`.
pub trait WorkflowDispatcher: Send + Sync {
    /// `Ok(binding_id)` once the child binding (with the job's receipt metadata)
    /// exists; `Err(reason)` when nothing was launched.
    fn dispatch<'a>(&'a self, job: &'a DispatchJob) -> DispatchFuture<'a>;
}

/// A notification the driver wants shown to a human.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowNotice {
    pub kind: &'static str,
    pub title: &'static str,
    pub body: String,
    pub source: &'static str,
    pub dedupe_key: String,
}

/// Shows [`WorkflowNotice`]s (desktop notification, push, …).
pub trait WorkflowNotifier: Send + Sync {
    fn notify(&self, notice: &WorkflowNotice) -> Result<(), String>;
}

/// Everything the driver needs. Cheap to clone.
#[derive(Clone)]
pub struct WorkflowDriver {
    pub workflows: Arc<WorkflowService>,
    pub bindings: Arc<TaskBindingService>,
    pub dispatcher: Arc<dyn WorkflowDispatcher>,
    pub notifier: Arc<dyn WorkflowNotifier>,
    pub emitter: Arc<dyn EventEmitter>,
}

pub async fn run_driver(
    driver: WorkflowDriver,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<String>,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    startup: RecoveryMode,
) {
    let mut state = LoopState {
        // The lease decides, when the recovery runs, whether `startup` stands
        // (docs/123 S4, §8.4 S8b-4).
        startup: Some(startup),
        ..LoopState::default()
    };
    // Recovery strictly precedes any dispatch in this process (docs/114 §6).
    if start_when_allowed(&driver, &mut state) {
        // A kick from before the start (the lease's first acquire) is covered by
        // the startup recovery that just ran.
        tokio::select! {
            biased;
            _ = driver.workflows.kicked() => {}
            () = std::future::ready(()) => {}
        }
    }
    let mut tick = tokio::time::interval(SAFETY_TICK);
    tick.tick().await;
    loop {
        while !state.pending.is_empty() {
            if *cancel.borrow() {
                return;
            }
            // Continuous wake-ups must not starve the safety tick's recovery.
            if tick_due(&mut tick).await {
                on_tick(&driver, &mut state);
            }
            if state.startup.is_some() || !driver.workflows.may_drive() {
                // `leaseEnforce` on and the lease is not held: park wake-ups until a
                // tick finds it held again. Always allowed without enforcement.
                let parked = std::mem::take(&mut state.pending);
                state.deferred.extend(parked);
                break;
            }
            let Some(id) = state.pending.pop_first() else {
                break;
            };
            if state.holds(&id) {
                // Not lost: requeued once the hold that covers it clears.
                state.deferred.insert(id);
                continue;
            }
            let announce = state.recovered.remove(&id);
            if !advance_announcing(&driver, &id, announce).await {
                // A failed pass changed nothing that would bring it back (the
                // rescan only lists the newest workflows): retry on the next tick.
                state.deferred.insert(id);
            }
            while let Ok(id) = rx.try_recv() {
                state.pending.insert(id);
            }
        }
        tokio::select! {
            changed = cancel.changed() => {
                if changed.is_err() || *cancel.borrow() {
                    return;
                }
            }
            _ = tick.tick() => on_tick(&driver, &mut state),
            // The lease was just acquired (S8b-4): do not wait for the safety tick.
            _ = driver.workflows.kicked() => on_tick(&driver, &mut state),
            id = rx.recv() => match id {
                Some(id) => { state.pending.insert(id); }
                None => return,
            },
        }
    }
}

#[derive(Default)]
struct LoopState {
    /// Startup recovery not run yet (only while waiting for the lease).
    startup: Option<RecoveryMode>,
    pending: BTreeSet<String>,
    /// Workflows whose claims recovery settled: their next pass announces a change.
    recovered: BTreeSet<String>,
    /// Workflows whose recovery did not complete; not advanced until it does.
    held: BTreeSet<String>,
    /// The last recovery could not even list claims: advance nothing.
    held_all: bool,
    /// Wake-ups that arrived for held workflows.
    deferred: BTreeSet<String>,
}

impl LoopState {
    fn holds(&self, id: &str) -> bool {
        self.held_all || self.held.contains(id)
    }
}

async fn tick_due(tick: &mut tokio::time::Interval) -> bool {
    tokio::select! {
        biased;
        _ = tick.tick() => true,
        () = std::future::ready(()) => false,
    }
}

/// Run the startup recovery once the driver may drive (at once without
/// `leaseEnforce`). `false` while it still waits for the lease.
fn start_when_allowed(driver: &WorkflowDriver, state: &mut LoopState) -> bool {
    if !driver.workflows.may_drive() {
        info!("[workflow] orchestration lease not held (leaseEnforce); driver waiting");
        return false;
    }
    if let Some(requested) = state.startup.take() {
        let mode = driver.workflows.startup_recovery_mode(requested);
        recover(driver, state, mode);
        enqueue_active(&driver.workflows, &mut state.pending);
    }
    true
}

fn on_tick(driver: &WorkflowDriver, state: &mut LoopState) {
    if state.startup.is_some() {
        start_when_allowed(driver, state);
        return;
    }
    if !driver.workflows.may_drive() {
        warn!(
            "[workflow] orchestration lease not held (leaseEnforce); recovery and dispatch paused"
        );
        return;
    }
    recover(driver, state, RecoveryMode::Shared);
    enqueue_active(&driver.workflows, &mut state.pending);
}

/// Settle claims with receipts and release stale ones, in every workflow
/// (terminal ones included). Settled workflows are queued and announced; ones
/// whose recovery failed part-way are held back until a later pass completes.
fn recover(driver: &WorkflowDriver, state: &mut LoopState, mode: RecoveryMode) {
    match driver.workflows.recover_claims(&driver.bindings, mode) {
        Ok(report) => {
            if !report.settled.is_empty() {
                info!(count = report.settled.len(), "[workflow] recovered claims");
            }
            if !report.incomplete.is_empty() {
                warn!(workflows = ?report.incomplete, "[workflow] claim recovery incomplete; held back");
            }
            state.recovered.extend(report.settled);
            state.held = report.incomplete.into_iter().collect();
            state.held_all = false;
        }
        Err(error) => {
            warn!(%error, "[workflow] claim recovery failed; nothing advances until it succeeds");
            state.held_all = true;
        }
    }
    // Owed announcements, including ones held back by an earlier pass, and
    // wake-ups deferred while their workflow was held.
    state.pending.extend(state.recovered.iter().cloned());
    let deferred = std::mem::take(&mut state.deferred);
    let (still_held, released): (BTreeSet<_>, BTreeSet<_>) =
        deferred.into_iter().partition(|id| state.holds(id));
    state.deferred = still_held;
    state.pending.extend(released);
}

fn enqueue_active(service: &WorkflowService, pending: &mut BTreeSet<String>) {
    match service.list(true, 200) {
        Ok(workflows) => pending.extend(workflows.into_iter().map(|workflow| workflow.id)),
        Err(error) => warn!(%error, "[workflow] listing active workflows failed"),
    }
}

pub async fn advance_one(driver: &WorkflowDriver, id: &str) {
    advance_announcing(driver, id, false).await;
}

/// One pass; `false` when it failed and should be retried. `announce` forces a
/// single `workflow-changed` (recovery already changed the workflow), folded into
/// the pass's own announcement.
async fn advance_announcing(driver: &WorkflowDriver, id: &str, announce: bool) -> bool {
    let outcome = match driver.workflows.advance(id, &driver.bindings) {
        Ok(Some(outcome)) => outcome,
        Ok(None) => return true,
        Err(error) => {
            warn!(workflow_id = %id, %error, "[workflow] advance failed; retrying on the next tick");
            if announce {
                emit_changed(driver, id);
            }
            return false;
        }
    };
    if let Some(index) = outcome.entered_approval {
        notify_approval(driver, &outcome.workflow, index);
    }
    if outcome.workflow.status.is_terminal() {
        finish_owned_parent(driver, &outcome.workflow);
    }
    let changed = announce || outcome.changed || !outcome.jobs.is_empty();
    for job in outcome.jobs {
        dispatch_job(driver, job).await;
    }
    if changed {
        emit_changed(driver, id);
    }
    true
}

async fn dispatch_job(driver: &WorkflowDriver, mut job: DispatchJob) {
    // Jobs of one pass launch serially; a queued one must not outlive its claim.
    match driver.workflows.renew_claim(&mut job) {
        Ok(true) => {}
        Ok(false) => {
            warn!(workflow_id = %job.workflow_id, task = %job.task_key, "[workflow] claim lost before launch; skipped");
            return;
        }
        Err(error) => {
            warn!(workflow_id = %job.workflow_id, task = %job.task_key, %error, "[workflow] claim renewal failed; skipped");
            return;
        }
    }
    info!(workflow_id = %job.workflow_id, stage = job.stage_index, task = %job.task_key, "[workflow] dispatch");
    let settled = match driver.dispatcher.dispatch(&job).await {
        Ok(binding_id) => driver.workflows.dispatch_succeeded(&job, &binding_id),
        Err(error) if dispatch_left_for_recovery(&error) => {
            warn!(workflow_id = %job.workflow_id, task = %job.task_key, %error, "[workflow] dispatch refused by handover or fence; claim left for recovery");
            return;
        }
        Err(error) => driver.workflows.dispatch_failed(&job, &error),
    };
    if let Err(error) = settled {
        warn!(workflow_id = %job.workflow_id, task = %job.task_key, %error, "[workflow] settle failed");
    }
}

fn notify_approval(driver: &WorkflowDriver, workflow: &Workflow, index: u32) {
    let stage = workflow.stages.get(index as usize);
    let title = driver
        .bindings
        .get(&workflow.id)
        .ok()
        .flatten()
        .map(|binding| binding.title)
        .unwrap_or_else(|| "Workflow".into());
    let notice = WorkflowNotice {
        kind: "workflow_approval",
        title: "Workflow approval needed",
        body: format!("{title} · {}", stage.map(|s| s.key.as_str()).unwrap_or("?")),
        source: "workflow",
        dedupe_key: format!("workflow_approval:{}:{index}", workflow.id),
    };
    if let Err(error) = driver.notifier.notify(&notice) {
        warn!(workflow_id = %workflow.id, %error, "[workflow] approval notification failed");
    }
}

/// A parent created by create_workflow mirrors the workflow's terminal outcome.
fn finish_owned_parent(driver: &WorkflowDriver, workflow: &Workflow) {
    let Ok(Some(parent)) = driver.bindings.get(&workflow.id) else {
        return;
    };
    let owned = parent
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get(WORKFLOW_OWNED_KEY))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !owned
        || matches!(
            parent.status,
            TaskBindingStatus::Completed | TaskBindingStatus::Failed
        )
    {
        return;
    }
    let (status, summary) = match workflow.status {
        WorkflowStatus::Done => (TaskBindingStatus::Completed, "workflow done".to_string()),
        _ => (
            TaskBindingStatus::Failed,
            workflow
                .stages
                .iter()
                .find_map(|stage| stage.error.clone())
                .unwrap_or_else(|| "workflow failed".into()),
        ),
    };
    if let Err(error) = driver.bindings.update(
        &workflow.id,
        UpdateTaskBindingRequest {
            status: Some(status),
            completion_summary: Some(summary),
            ..Default::default()
        },
    ) {
        warn!(workflow_id = %workflow.id, %error, "[workflow] parent status sync failed");
    }
}

fn emit_changed(driver: &WorkflowDriver, id: &str) {
    let _ = driver
        .emitter
        .emit(WORKFLOW_CHANGED_EVENT, json!({ "id": id }));
}

#[cfg(test)]
#[path = "workflow_driver_tests.rs"]
mod tests;
