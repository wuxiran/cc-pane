//! Process-owned leases and the reaper survive a UI disconnect and a term handover.
//! Only the current term supplies an HTTP token and a weak follower database.
use std::sync::{Arc, Weak};

use super::{db::HostDb, surface::HostSeed};
use axum::Router;
use cc_panes_core::repository::{Database, HeavyCommandsRepository, OrchestrationWriter};
use cc_panes_core::services::{
    heavy_job_environment::AppHeavyJobEnvironment,
    heavy_job_runtime::{HeavyJobRuntime, LONG_POLL_MAX},
};
use cc_panes_orchestrator::{
    heavy_jobs::{router, HeavyJobGateState},
    token::OrchestratorToken,
};
use parking_lot::RwLock;
use tokio::runtime::Handle;

pub(crate) struct DaemonGate {
    runtime: Arc<HeavyJobRuntime>,
    database: Arc<RwLock<TermLedger>>,
}

/// The current term's follower database (weak) and its fenced writer.
#[derive(Default)]
struct TermLedger {
    database: Weak<Database>,
    writer: OrchestrationWriter,
}

impl TermLedger {
    /// A queued release keeps this repository past the term; its writes still
    /// re-check the term's fence inside each write transaction.
    fn repository(&self) -> Option<Arc<HeavyCommandsRepository>> {
        let db = self.database.upgrade()?;
        Some(Arc::new(HeavyCommandsRepository::with_writer(
            db,
            self.writer.clone(),
        )))
    }
}

impl DaemonGate {
    pub(crate) fn private_router(&self, token: &str) -> Router {
        router(Arc::new(HeavyJobGateState::for_runtime(
            token.into(),
            self.runtime.clone(),
        )))
    }

    pub(super) fn new(seed: &HostSeed) -> Self {
        let database = Arc::new(RwLock::new(TermLedger::default()));
        let current = database.clone();
        let backend = seed.terminal_backend.clone();
        let env = AppHeavyJobEnvironment::new(
            seed.settings.clone(),
            Arc::new(move || backend.clone()),
            Arc::new(move || current.read().repository()),
            seed.events.clone(),
        )
        .on_runtime(Handle::current());
        let runtime = Arc::new(HeavyJobRuntime::new(Arc::new(env), LONG_POLL_MAX));
        runtime.spawn_reaper(|task| {
            tokio::spawn(task);
        });
        Self { runtime, database }
    }

    /// Called when a term ends: a thread that still holds the old term's
    /// `Database` must not let the process-lifetime gate write without a lease.
    pub(super) fn detach(&self) {
        *self.database.write() = TermLedger::default();
    }
}

pub(super) fn routes(
    seed: &HostSeed,
    db: &HostDb,
    writer: &OrchestrationWriter,
    token: OrchestratorToken,
) -> Router {
    let gate = seed.control.heavy.get_or_init(|| DaemonGate::new(seed));
    *gate.database.write() = TermLedger {
        database: Arc::downgrade(&db.database()),
        writer: writer.clone(),
    };
    router(Arc::new(HeavyJobGateState::for_runtime(
        token,
        gate.runtime.clone(),
    )))
}

#[cfg(test)]
#[path = "heavy_tests.rs"]
mod tests;
