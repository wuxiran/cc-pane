//! S9. The shared launch pipeline owns request validation, deadlines, receipts and
//! compensation. This adapter owns the in-process PTY and the term's workflow driver.
use std::sync::Arc;
use std::time::Duration;

use cc_panes_core::events::EventEmitter;
use cc_panes_core::models::CreateSessionRequest;
use cc_panes_core::services::session_launch::{
    handover_refused_before_create, CreatedTerminalSession, LaunchHistoryBackfill,
    LaunchHistoryBackfillRequest, LaunchSessionBackend, TerminalBackendKind,
};
use cc_panes_core::services::{
    codex_session_service, launch_trust_service, LaunchHistoryService, LaunchProfileService,
    LeaseService, LeaseStartup, ProviderService, SessionRestoreService, SettingsService,
    TerminalBackend, WorkflowLease, WorkflowService, WorkspaceService,
};
use cc_panes_core::utils::{AppError, AppResult};
use cc_panes_orchestrator::service::workflow_tools::spawn_workflow_driver;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::orchestrator_control::OrchestratorControl;
use crate::server::DaemonConfig;

use super::gate::InflightGate;
use super::surface::{HostSeed, TermSurface};

pub(super) struct Driver {
    gate: Arc<InflightGate>,
    cancel: watch::Sender<bool>,
    task: JoinHandle<()>,
    membership: JoinHandle<()>,
}

impl Driver {
    pub fn start(
        surface: &TermSurface,
        service: Arc<LeaseService>,
        exclusive_startup: bool,
        control: Arc<OrchestratorControl>,
        gate: Arc<InflightGate>,
    ) -> Self {
        let state = surface.state();
        let workflows = state.late_services.workflow.get().expect("term workflows");
        let mut changes = control.host_link().subscribe();
        let membership = control.clone();
        let admission = gate.clone();
        workflows.set_drive_guard(Arc::new(move || {
            admission.is_open() && membership.host_link().may_drive()
        }));
        let lease = WorkflowLease {
            service,
            enforce: true,
            startup: LeaseStartup::Term { exclusive_startup },
        };
        let handle = surface.handle();
        let _entered = handle.enter();
        let (cancel, rx) = watch::channel(false);
        let task = spawn_workflow_driver(state.clone(), rx, Some(lease)).expect("term workflows");
        control.set_workflows(Arc::downgrade(&workflows));
        let membership = handle.spawn(async move {
            let mut retry = tokio::time::interval(Duration::from_secs(15));
            retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            retry.tick().await;
            loop {
                tokio::select! {
                    changed = changes.changed() => {
                        if changed.is_err() { break; }
                        if control.host_link().may_drive() { workflows.kick(); }
                    }
                    // A missed WebView event, a full queue or a refused claim is not an ack.
                    _ = retry.tick() => control.replay_pending_launches(),
                }
            }
        });
        Self {
            gate,
            cancel,
            task,
            membership,
        }
    }

    pub fn cancel(&self) {
        self.membership.abort();
        self.cancel.send_replace(true);
    }

    pub fn abort(self) {
        self.gate.retire();
        self.cancel();
        self.task.abort();
    }
}

pub(super) struct DaemonSessionBackend {
    control: Arc<OrchestratorControl>,
    daemon: DaemonConfig,
    profiles: Arc<LaunchProfileService>,
    workspaces: Arc<WorkspaceService>,
    settings: Arc<SettingsService>,
    providers: Arc<ProviderService>,
    restore: Arc<SessionRestoreService>,
    workflows: Arc<WorkflowService>,
    gate: Arc<InflightGate>,
    events: Arc<dyn EventEmitter>,
}

impl DaemonSessionBackend {
    pub fn new(
        seed: &HostSeed,
        restore: Arc<SessionRestoreService>,
        gate: Arc<InflightGate>,
        workflows: Arc<WorkflowService>,
    ) -> Self {
        Self {
            control: seed.control.clone(),
            daemon: seed.daemon.clone(),
            profiles: seed.launch_profile_service.clone(),
            workspaces: seed.workspace_service.clone(),
            settings: seed.settings.clone(),
            providers: seed.provider_service.clone(),
            restore,
            workflows,
            gate,
            events: seed.events.clone(),
        }
    }
}

fn require_term(workflows: &WorkflowService, gate: &InflightGate) -> AppResult<()> {
    if let Some(lease) = workflows.lease() {
        if let Some(fence) = lease.service.fence() {
            if lease.service.holds_fence(&fence)? && !gate.retired() {
                return Ok(());
            }
        }
    }
    Err(AppError::coded(
        "ORCHESTRATOR_HANDOVER",
        "the orchestration term has ended",
    ))
}

impl LaunchSessionBackend for DaemonSessionBackend {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.daemon.terminal_backend_arc()
    }

    fn may_authorize_unattended(
        &self,
        session_id: &str,
        lease: Option<&cc_panes_core::repository::LeaseRepository>,
    ) -> bool {
        let Some(fence) = self.workflows.lease().and_then(|term| term.service.fence()) else {
            return false;
        };
        let Some(row) = lease.and_then(cc_panes_core::services::task_queue_worker::active_lease)
        else {
            return false;
        };
        row.epoch == fence.epoch
            && row.owner_id.as_deref() == Some(fence.owner_id.as_str())
            && self.gate.is_open()
            && !self.gate.retired()
            && self.control.host_link().may_consume_task_queue()
            && self.daemon.may_write_session(
                session_id,
                self.control.providers().primary_instance().as_deref(),
            )
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        TerminalBackendKind::InProcess
    }

    fn create_session(
        &self,
        mut request: CreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        // Every launch reaching this backend was already admitted (tool call, REST
        // request, workflow dispatch, queue or automation permit). A graceful
        // handover lets admitted work finish, so this is a counted continuation of
        // that admission, not a new one; it refuses only once the term retired.
        let _in_flight = self
            .gate
            .enter_admitted()
            .ok_or_else(|| handover_refused_before_create("the host is draining"))?;
        require_term(&self.workflows, &self.gate).map_err(|error| {
            if error.code() == Some("ORCHESTRATOR_HANDOVER") {
                handover_refused_before_create(error.message())
            } else {
                error
            }
        })?;
        self.daemon.reload_settings_if_due();
        let workspace = request
            .workspace_name
            .as_deref()
            .and_then(|name| self.workspaces.get_workspace(name).ok());
        self.profiles
            .pin_effective_yolo_mode(&mut request, workspace.as_ref());
        launch_trust_service::prepare_registered_trust(
            cc_cli_adapters::builtin_registry(),
            &self.settings,
            &self.workspaces,
            &self.providers,
            &request,
        );
        // Provider, SSH and privacy settings are resolved inside this same TerminalService.
        let workflows = self.workflows.clone();
        let gate = self.gate.clone();
        let outcome = self
            .daemon
            .create_host_session(request, &self.restore, move || {
                require_term(&workflows, &gate)
            })?;
        Ok(CreatedTerminalSession {
            session_id: outcome.session_id,
            backend: self.backend(),
            reused_existing: false,
            resolved_model_id: outcome.resolved_model_id,
            resolved_account_id: outcome.resolved_account_id,
            resolved_provider_id: outcome.resolved_provider_id,
            launch_warnings: outcome.launch_warnings,
        })
    }
}

impl LaunchHistoryBackfill for DaemonSessionBackend {
    fn spawn_launch_history_backfill(
        &self,
        history: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        if cc_cli_adapters::resume_id_strategy_for(&request.cli_tool)
            .title_fallback()
            .is_none()
            || !self
                .settings
                .get_settings()
                .terminal
                .resume_id_backfill_enabled
                .unwrap_or(false)
        {
            return;
        }
        let events = self.events.clone();
        let workflows = self.workflows.clone();
        let gate = self.gate.clone();
        let request = Arc::new(request);
        tokio::spawn(async move {
            for attempt in 0..15 {
                let Some(guard) = gate.enter() else { break };
                let (history, request, workflows, events) = (
                    history.clone(),
                    request.clone(),
                    workflows.clone(),
                    events.clone(),
                );
                let admission = gate.clone();
                let done = tokio::task::spawn_blocking(move || {
                    let _guard = guard;
                    if !matches!(history.find_by_launch_id(&request.launch_id), Ok(Some(row)) if row.resume_session_id.is_none()) {
                        return true;
                    }
                    let Ok(Some(id)) = codex_session_service::detect_launch_session(
                        &request.project_path, request.workspace_path.as_deref(), &request.runtime_kind, request.wsl_distro.as_deref(), &request.after_ts,
                    ) else { return false };
                    if require_term(&workflows, &admission).is_err() { return true; }
                    if let Ok(Some(selected)) = history.update_resume_session_with_source_by_pty_with_result(&request.pty_session_id, &id, "backfill") {
                        let _ = events.emit("history-updated", serde_json::json!({
                            "source": "launch-backfill", "recordId": selected.record_id,
                            "launchId": request.launch_id, "ptySessionId": request.pty_session_id,
                            "resumeSessionId": selected.resume_session_id, "resumeSource": selected.resume_source
                        }));
                    }
                    true
                }).await.unwrap_or(true);
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(if attempt < 4 { 500 } else { 2000 }))
                    .await;
            }
        });
    }
}

#[cfg(test)]
#[path = "queue_permission_tests.rs"]
mod queue_permission_tests;
