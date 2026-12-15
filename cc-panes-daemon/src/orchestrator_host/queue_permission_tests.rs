//! No PTYs, accounts or live configuration. Exercise the production authority
//! through a real follower, a real session claim and the control registry.
use super::*;
use crate::orchestrator_host::{
    db::HostDb,
    supervisor_tests::{steal, Env},
    surface::TermIdentity,
    surface_tests::test_seed,
};
use crate::ui_provider::DirectedQueue;
use cc_panes_api::control::{capabilities, UiProviderHello};
use cc_panes_core::models::orchestration_lease::{
    AcquireOutcome, LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use cc_panes_core::services::session_launch::HANDOVER_REFUSED_BEFORE_CREATE;

#[tokio::test]
async fn unattended_permission_requires_the_live_queue_host_and_the_current_session_claim() {
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    let gate = InflightGate::new();
    let db = HostDb::open(&env.db_path).expect("follower");
    let surface = TermSurface::build(
        &seed,
        &db,
        gate.clone(),
        TermIdentity {
            token: "test-token".into(),
            bridge_token: "test-bridge".into(),
            started_at: 1,
        },
    )
    .expect("term surface");
    let state = surface.state();
    let repo = state
        .late_services
        .orchestration_lease
        .get()
        .expect("lease repository");
    let allowed = || {
        state
            .terminal_backend
            .may_authorize_unattended("s", Some(repo.as_ref()))
    };
    assert!(!allowed());
    let service = Arc::new(db.lease_service(LeaseOwner {
        id: "daemon-test".into(),
        kind: LeaseOwnerKind::Daemon,
        pid: std::process::id(),
        started_at: 1,
        protocol: ORCHESTRATOR_PROTOCOL,
    }));
    assert!(matches!(
        service.acquire().unwrap(),
        AcquireOutcome::Acquired(_)
    ));
    state
        .late_services
        .workflow
        .get()
        .unwrap()
        .set_lease(Some(WorkflowLease {
            service,
            enforce: true,
            startup: LeaseStartup::Term {
                exclusive_startup: true,
            },
        }));
    assert!(!allowed(), "the gate has not opened");
    gate.open();
    assert!(allowed(), "no desktop, no outstanding claim");
    seed.daemon
        .try_claim_session("s", "desktop", None)
        .expect("claim");
    assert!(
        !allowed(),
        "a foreign claim is not an in-process permission"
    );
    let control = &seed.control;
    let id = control.providers().next_connection_id();
    control.host_link().connection_opened(id, true);
    let (queue, _rx) = DirectedQueue::channel(id, 8);
    let hello = UiProviderHello {
        protocol: 1,
        instance_id: "desktop".into(),
        app_version: "test".into(),
        orchestrator_protocol: 1,
        bridge_endpoint: None,
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.into(),
            capabilities::UI_CALL_HANDSHAKE_V1.into(),
            capabilities::HOST_COORDINATION_V1.into(),
            capabilities::TASK_QUEUE_HOST_V1.into(),
        ],
    };
    control
        .providers()
        .register(id, &hello, &queue, &control.host_state())
        .unwrap();
    assert!(!allowed(), "no queue ownership negotiation yet");
    control
        .host_link()
        .hello_with_services(id, 1, true, true, false, true);
    assert!(allowed(), "the connected primary owns this PTY");
    seed.daemon.force_claim_session("s", "other", None);
    assert!(!allowed(), "a transfer revokes automatic authority");
    assert!(seed.daemon.release_session_claim("s", "other"));
    assert!(allowed());
    gate.close();
    assert!(!allowed(), "normal handover");
    gate.open();
    steal(&env, "other");
    assert!(!allowed(), "another epoch owns the lease");
    surface
        .shutdown(Duration::from_secs(2), Duration::from_secs(2))
        .await;
}

/// A graceful handover lets already-admitted launches finish: the blocking create
/// under a held admission is not refused just because the gate closed. Without an
/// outer admission, or once retired, it is refused before creating anything.
#[tokio::test]
async fn an_admitted_launch_is_not_refused_by_a_draining_gate() {
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    let gate = InflightGate::new();
    let db = HostDb::open(&env.db_path).expect("follower");
    let surface = TermSurface::build(
        &seed,
        &db,
        gate.clone(),
        TermIdentity {
            token: "test-token".into(),
            bridge_token: "test-bridge".into(),
            started_at: 1,
        },
    )
    .expect("term surface");
    let backend = surface.state().terminal_backend.clone();
    let request = || -> CreateSessionRequest {
        serde_json::from_value(serde_json::json!({
            "projectPath": env.data_dir().join("missing").to_string_lossy(),
            "cols": 80,
            "rows": 24,
        }))
        .expect("request")
    };
    let create = |request| {
        let backend = backend.clone();
        async move {
            tokio::task::spawn_blocking(move || backend.create_session(request))
                .await
                .unwrap()
                .err()
                .expect("no lease is held in this test")
                .to_string()
        }
    };
    gate.open();
    let outer = gate.enter().expect("dispatch admitted");
    gate.close();
    let error = create(request()).await;
    assert!(
        error.starts_with(HANDOVER_REFUSED_BEFORE_CREATE) && error.contains("term has ended"),
        "the admitted launch passed the draining gate and reached the term check: {error}"
    );
    gate.retire();
    let error = create(request()).await;
    assert!(
        error.starts_with(HANDOVER_REFUSED_BEFORE_CREATE) && error.contains("draining"),
        "{error}"
    );
    drop(outer);
    surface
        .shutdown(Duration::from_secs(2), Duration::from_secs(2))
        .await;
}

#[path = "offline_queue_tests.rs"]
mod offline_queue_tests;
