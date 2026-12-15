//! Automation scheduling follows a hosting term. Headless ACP runs on the
//! process runtime so cancellation can still stop a child during term teardown.
use super::{gate::InflightGate, HostSeed};
use cc_panes_core::models::orchestration_lease::LeaseFence;
use cc_panes_core::services::{
    automation_engine::AcpAutomationEngine, automation_service::AutomationService, LeaseService,
};
use cc_panes_core::utils::AppError;
use cc_panes_orchestrator::{auth::verify_token, service::AppState};
use std::sync::{Arc, OnceLock};

type Term = (Arc<LeaseService>, LeaseFence);

pub(super) struct Automations {
    term: Arc<OnceLock<Term>>,
    service: Arc<AutomationService>,
}

fn unavailable() -> AppError {
    AppError::coded(
        "AUTOMATION_HOST_UNAVAILABLE",
        "Automation host is handing over",
    )
}

impl Automations {
    pub(super) fn new(seed: &HostSeed, gate: Arc<InflightGate>) -> Option<Self> {
        if !seed.automations_enabled {
            return None;
        }
        let term = Arc::new(OnceLock::<Term>::new());
        let active = term.clone();
        let control = seed.control.clone();
        let engine = AcpAutomationEngine {
            paths: seed.app_paths.clone(),
            acp: seed.shared_acp(),
            events: Arc::new(cc_panes_core::events::NoopEmitter),
            dsh: None,
        };
        let service = Arc::new(AutomationService::new(
            seed.app_paths.data_dir().join("automations"),
            seed.acp_runtime.clone(),
            Arc::new(engine),
            seed.events.clone(),
            move || {
                let (lease, fence) = active.get().ok_or_else(unavailable)?;
                let permit = gate.enter().ok_or_else(unavailable)?;
                if !control.host_link().may_schedule_automations() || !lease.holds_fence(fence)? {
                    return Err(unavailable());
                }
                Ok(Box::new(permit))
            },
        ));
        Some(Self { term, service })
    }

    pub(super) fn routes(&self, state: &AppState) -> axum::Router {
        let session = state.token.clone();
        let bridge = state.bridge_token.clone();
        cc_panes_api::automation_routes::router(self.service.clone(), move |request| {
            // No new autonomous writes via terminal-injected credentials.
            let privileged = bridge.current();
            (!privileged.is_empty()
                && privileged != session.current()
                && verify_token(request.headers(), &privileged))
                || (matches!(
                    *request.method(),
                    axum::http::Method::GET | axum::http::Method::HEAD
                ) && verify_token(request.headers(), &session.current()))
        })
    }

    pub(super) fn activate(&self, lease: Arc<LeaseService>, fence: LeaseFence) {
        if self.term.set((lease, fence)).is_ok() {
            self.service.start_scheduler();
        }
    }

    pub(super) fn stop(&self) {
        self.service.shutdown();
    }
}

impl Drop for Automations {
    fn drop(&mut self) {
        self.stop();
    }
}
