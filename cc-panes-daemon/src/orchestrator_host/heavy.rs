//! Process-owned leases and the reaper survive a UI disconnect and a term handover.
//! Only the current term supplies an HTTP token and a weak follower database.
use std::sync::{Arc, Weak};

use super::{db::HostDb, surface::HostSeed};
use axum::Router;
use cc_panes_core::repository::{Database, HeavyCommandsRepository};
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
    database: Arc<RwLock<Weak<Database>>>,
}

impl DaemonGate {
    pub(crate) fn private_router(&self, token: &str) -> Router {
        router(Arc::new(HeavyJobGateState::for_runtime(
            token.into(),
            self.runtime.clone(),
        )))
    }

    pub(super) fn new(seed: &HostSeed) -> Self {
        let database = Arc::new(RwLock::new(Weak::<Database>::new()));
        let current = database.clone();
        let backend = seed.terminal_backend.clone();
        let env = AppHeavyJobEnvironment::new(
            seed.settings.clone(),
            Arc::new(move || backend.clone()),
            Arc::new(move || {
                current
                    .read()
                    .upgrade()
                    .map(|db| Arc::new(HeavyCommandsRepository::new(db)))
            }),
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
        *self.database.write() = Weak::new();
    }
}

pub(super) fn routes(seed: &HostSeed, db: &HostDb, token: OrchestratorToken) -> Router {
    let gate = seed.control.heavy.get_or_init(|| DaemonGate::new(seed));
    *gate.database.write() = Arc::downgrade(&db.database());
    router(Arc::new(HeavyJobGateState::for_runtime(
        token,
        gate.runtime.clone(),
    )))
}

#[cfg(test)]
mod tests {
    use super::super::{supervisor_tests::Env, surface_tests::test_seed};
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn post(router: &Router, path: &str, token: &str, value: Value) -> (u16, Value) {
        let req = Request::post(path)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(value.to_string()))
            .unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        (
            response.status().as_u16(),
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 16).await.unwrap())
                .unwrap(),
        )
    }

    #[tokio::test]
    async fn one_gate_survives_a_term_change_but_does_not_keep_the_previous_bearer() {
        let env = Env::new();
        let (seed, _) = test_seed(env.data_dir());
        let db = HostDb::open(&env.db_path).unwrap();
        let mut settings = seed.settings.get_settings();
        settings.performance.heavy_gate_enabled = true;
        settings.performance.heavy_gate_slots = Some(1);
        seed.settings.update_settings(settings).unwrap();
        let one = routes(&seed, &db, "one".into());
        let req = |id: &str| json!({"sessionId":id,"cmd":"cargo test"});
        let (_, granted) = post(&one, "/acquire", "one", req("a")).await;
        assert_eq!(granted["outcome"], "granted");
        let lease = json!({"leaseId":granted["leaseId"]});
        drop(one);
        drop(db);
        let db = HostDb::open(&env.db_path).unwrap();
        let private = seed.control.heavy.get().unwrap().private_router("private");
        assert_eq!(
            post(&private, "/heartbeat", "one", lease.clone()).await.0,
            401
        );
        assert_eq!(
            post(&private, "/heartbeat", "private", lease.clone())
                .await
                .1["alive"],
            true
        );
        assert_eq!(
            post(&private, "/acquire", "private", req("b")).await.1["outcome"],
            "queued"
        );
        let two = routes(&seed, &db, "two".into());
        assert_eq!(post(&two, "/heartbeat", "one", lease.clone()).await.0, 401);
        assert_eq!(
            post(&two, "/heartbeat", "two", lease.clone()).await.1["alive"],
            true
        );
        assert_eq!(
            post(&two, "/acquire", "two", req("b")).await.1["outcome"],
            "queued"
        );
        assert_eq!(
            post(&two, "/release", "two", lease).await.1["released"],
            true
        );
        assert_eq!(
            post(&two, "/acquire", "two", req("b")).await.1["outcome"],
            "granted"
        );
    }

    #[tokio::test]
    async fn ending_a_term_detaches_its_database_even_while_something_keeps_it_alive() {
        let env = Env::new();
        let (seed, _) = test_seed(env.data_dir());
        let db = HostDb::open(&env.db_path).unwrap();
        let _router = routes(&seed, &db, "one".into());
        let gate = seed.control.heavy.get().unwrap();
        assert!(gate.database.read().upgrade().is_some());
        // A lingering term thread still holds the Database after the lease is lost.
        let lingering = db.database();
        seed.detach_term_database();
        assert!(gate.database.read().upgrade().is_none());
        drop(lingering);
    }
}
