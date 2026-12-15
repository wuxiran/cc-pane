//! UI adapter. A desktop behind a queue-aware daemon is a producer only.
use std::sync::Arc;

use cc_cli_adapters::CliToolRegistry;
use cc_panes_core::models::orchestration_lease::LeaseRow;
use cc_panes_core::repository::LeaseRepository;
use cc_panes_core::services::{
    app_instance_id,
    task_queue_worker::{active_lease, Consumer, QueueHost, UPDATED},
    SessionStateMachine, SettingsService, TaskQueueService,
};
use cc_panes_core::utils::{orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE, AppPaths};
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::task_queue_snapshot_for_session;
use crate::services::{
    orchestrator_service::OrchestratorLifecycle, LaunchHistoryService, OrchestratorService,
    TerminalBackendState,
};
use crate::utils::AppResult;

pub struct TaskQueueWorker(Consumer);

impl TaskQueueWorker {
    pub fn start(
        app: AppHandle,
        service: Arc<TaskQueueService>,
        terminal_backend: Arc<TerminalBackendState>,
        machine: Arc<SessionStateMachine>,
        history: Arc<LaunchHistoryService>,
        registry: Arc<CliToolRegistry>,
    ) -> AppResult<Arc<Self>> {
        let local_only = app
            .state::<Arc<SettingsService>>()
            .get_settings()
            .orchestrator
            .desktop_is_host();
        let data_dir = app.state::<Arc<AppPaths>>().data_dir().to_owned();
        let lease = app.state::<Arc<LeaseRepository>>().inner().clone();
        let orchestrator = app.state::<Arc<OrchestratorService>>().inner().clone();
        let manifest = data_dir.join(ORCHESTRATOR_MANIFEST_FILE);
        let epoch = Arc::new(move || {
            // Preserve desktop-only startup without waiting for HTTP availability.
            if local_only {
                return Some(0);
            }
            let row = active_lease(&lease)?;
            if row.owner_id.as_deref() == Some(app_instance_id()) {
                return (orchestrator.status().lifecycle == OrchestratorLifecycle::Ready)
                    .then_some(row.epoch);
            }
            // An already running, pre-queue daemon can legitimately own orchestration.
            // Fall back only on a live, matching manifest. Never infer ownership
            // from an unreadable file or the brief publication/retirement gap.
            let value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&manifest).ok()?).ok()?;
            legacy_daemon_epoch(&row, &value)
        });
        let backend = terminal_backend.clone();
        let publish_service = service.clone();
        let host = QueueHost {
            service,
            machine,
            data_dir,
            epoch,
            backend: Arc::new(move || backend.backend()),
            enter: Arc::new(|| Some(Box::new(()))),
            may_write: Arc::new(|_| true), // BackendTaskQueueDispatchGateway checks the local write claim.
            publish: Arc::new(move |id| {
                if let Ok(snapshot) = task_queue_snapshot_for_session(
                    &publish_service,
                    &terminal_backend,
                    &history,
                    &registry,
                    id,
                    false,
                ) {
                    let _ = app.emit(UPDATED, snapshot);
                }
            }),
        };
        Ok(Arc::new(Self(Consumer::start(
            tauri::async_runtime::handle().inner(),
            host,
        ))))
    }

    pub fn schedule(&self, session_id: impl Into<String>) {
        self.0.schedule(session_id);
    }
    pub fn schedule_all(&self) {
        self.0.schedule_all();
    }
    pub fn stop(&self) {
        self.0.stop();
    }
}

fn legacy_daemon_epoch(row: &LeaseRow, value: &serde_json::Value) -> Option<i64> {
    (row.owner_kind.as_deref() == Some("daemon")
        && row.pid.is_some()
        && value["pid"].as_i64() == row.pid
        && row.started_at.is_some()
        && value["startedAt"].as_i64() == row.started_at
        && value["lifecycle"] == "ready"
        && value.get("daemonTaskQueue").is_none())
    .then_some(row.epoch)
}
