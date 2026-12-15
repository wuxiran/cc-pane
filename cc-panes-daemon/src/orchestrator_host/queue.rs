//! Only the live local orchestration term consumes queued PTY input.
//! No authority is inherited from an old desktop or a foreign session claim.
use std::sync::Arc;

use cc_panes_core::services::{
    task_queue_worker::{active_lease, Consumer, Permit, QueueHost, UPDATED},
    AutomaticWriteAuthority, LeaseService,
};

use super::{
    gate::InflightGate,
    surface::{HostSeed, TermSurface},
};

pub(super) fn start(
    surface: &TermSurface,
    seed: &HostSeed,
    lease: Arc<LeaseService>,
    gate: Arc<InflightGate>,
) -> Option<Consumer> {
    let state = surface.state();
    let repo = state.late_services.orchestration_lease.get()?;
    let fence = lease.fence()?;
    let control = seed.control.clone();
    let admission = gate.clone();
    let epoch = Arc::new(move || {
        if !gate.is_open() || gate.retired() || !control.host_link().may_consume_task_queue() {
            return None;
        }
        let row = active_lease(&repo)?;
        (row.epoch == fence.epoch && row.owner_id.as_deref() == Some(fence.owner_id.as_str()))
            .then_some(fence.epoch)
    });
    let daemon = seed.daemon.clone();
    let control = seed.control.clone();
    let may_write = Arc::new(move |id: &str| {
        let primary = control.providers().primary_instance();
        daemon.may_write_session(id, primary.as_deref())
    });
    let backend = seed.terminal_backend.clone();
    let history = state.launch_history_service.clone();
    let registry = seed.terminal_service.cli_registry().clone();
    let service = state.task_queue_service.clone();
    let terminal = backend.clone();
    let writable = may_write.clone();
    let control = seed.control.clone();
    let host = QueueHost {
        service: state.task_queue_service.clone(),
        machine: state.session_state_machine.clone(),
        data_dir: seed.app_paths.data_dir().to_owned(),
        epoch,
        may_write,
        enter: Arc::new(move || admission.enter().map(|guard| Box::new(guard) as Permit)),
        backend: Arc::new(move || backend.clone()),
        publish: Arc::new(move |id| {
            if control.providers().primary_instance().is_none() {
                return;
            }
            let Ok(mut snapshot) = service.snapshot(id) else {
                return;
            };
            snapshot.unattended_supported = writable(id)
                && terminal
                    .get_session_status(id)
                    .ok()
                    .flatten()
                    .is_some_and(|s| !s.status.is_terminal())
                && matches!(
                    terminal.automatic_write_authority(id),
                    Ok(AutomaticWriteAuthority::ExclusiveInProcess
                        | AutomaticWriteAuthority::EnforcedLease { .. })
                )
                && history
                    .find_by_pty_session_id(id)
                    .ok()
                    .flatten()
                    .and_then(|row| registry.get(&row.cli_tool))
                    .and_then(|adapter| adapter.permission_request_capability())
                    .is_some();
            if let Ok(payload) = serde_json::to_value(snapshot) {
                control.providers().host_event(UPDATED, payload, false);
            }
        }),
    };
    Some(Consumer::start(&surface.handle(), host))
}
