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
        let permissions = seed.follow_background.then(|| seed.settings.clone());
        let control = seed.control.clone();
        let hosted = seed.daemon.hosted_work();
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
                if permissions.as_ref().is_some_and(|prefs| {
                    !prefs
                        .get_settings()
                        .orchestrator
                        .background
                        .effective()
                        .automations
                }) {
                    return Err(unavailable());
                }
                let (lease, fence) = active.get().ok_or_else(unavailable)?;
                let permit = gate.enter().ok_or_else(unavailable)?;
                if !control.host_link().may_schedule_automations() || !lease.holds_fence(fence)? {
                    return Err(unavailable());
                }
                // Held with the permit for the whole run; refused once an idle
                // shutdown has begun (the occurrence is not advanced).
                let work = hosted.admit().map_err(|_| unavailable())?;
                Ok(Box::new((permit, work)))
            },
        ));
        Some(Self { term, service })
    }

    pub(super) fn routes(&self, state: &AppState, desktop: axum::Router) -> axum::Router {
        use axum::{
            extract::Request,
            middleware::{self, Next},
        };
        use tower::ServiceExt;
        let defs = self.service.clone();
        let desktop_token = state.bridge_token.clone();
        let public = state.token.clone();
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
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            let desktop = desktop.clone();
            let token = desktop_token.current();
            let use_desktop = request.method() == axum::http::Method::POST
                && !token.is_empty()
                && token != public.current()
                && verify_token(request.headers(), &token)
                && request
                    .uri()
                    .path()
                    .strip_prefix('/')
                    .and_then(|p| p.strip_suffix("/run"))
                    .and_then(|id| defs.get(id).ok())
                    .is_some_and(|def| {
                        cc_panes_core::services::acp_engine::desktop_required(&def.engine_id)
                    });
            async move {
                if use_desktop {
                    desktop
                        .oneshot(request)
                        .await
                        .expect("infallible desktop bridge")
                } else {
                    next.run(request).await
                }
            }
        }))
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
