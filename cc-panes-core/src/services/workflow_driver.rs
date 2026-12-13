//! Staged workflow driver (docs/114, docs/121 §3.1): ports.
//!
//! The driver consumes [`WorkflowService::advance`] outcomes and talks to the
//! outside world only through three ports, so it can run in any host process:
//! [`WorkflowDispatcher`] launches a claimed job, [`WorkflowNotifier`] asks a
//! human to approve a stage, and [`EventEmitter`] tells UIs that a workflow
//! changed.
use crate::events::EventEmitter;
use crate::services::{DispatchJob, TaskBindingService, WorkflowService};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Event sent when a workflow's persisted state changed; payload `{"id": <workflowId>}`.
/// Frontend contract: the value must not change.
pub const WORKFLOW_CHANGED_EVENT: &str = "workflow-changed";

/// Result of one dispatch: the receipt binding id, or the reason recorded on the task.
pub type DispatchFuture<'a> = Pin<Box<dyn Future<Output = Result<String, String>> + Send + 'a>>;

/// Launches one claimed job as a child TaskBinding under the workflow.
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
