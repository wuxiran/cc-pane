use super::super::{supervisor_tests::Env, surface_tests::test_seed};
use super::*;
use axum::body::{to_bytes, Body};
use axum::http::Request;
use serde_json::{json, Value};
use tower::ServiceExt;

fn writer(env: &Env) -> OrchestrationWriter {
    OrchestrationWriter::managed(env.data_dir())
}

fn set_term(env: &Env, epoch: i64, owner: &str) {
    env.desktop_db
        .connection()
        .unwrap()
        .execute(
            "UPDATE orchestration_leases SET epoch = ?1, owner_id = ?2",
            (epoch, owner),
        )
        .unwrap();
}

fn target_of(env: &Env, id: i64) -> Option<String> {
    env.desktop_db
        .connection()
        .unwrap()
        .query_row(
            "SELECT target FROM heavy_commands WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn a_release_queued_before_a_takeover_cannot_mark_the_successors_ledger() {
    use cc_panes_core::models::orchestration_lease::LeaseFence;
    use cc_panes_core::models::{HeavyCommandSource, NewHeavyCommand};
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    let db = HostDb::open(&env.db_path).unwrap();
    set_term(&env, 7, "a");
    let term = writer(&env);
    term.install(LeaseFence {
        epoch: 7,
        owner_id: "a".into(),
    })
    .unwrap();
    let _router = routes(&seed, &db, &term, "one".into());
    let desktop = HeavyCommandsRepository::new(env.desktop_db.clone());
    let row = |cmd: &str| {
        desktop
            .insert(&NewHeavyCommand {
                session_id: "s".into(),
                context: Default::default(),
                cmd_normalized: cmd.into(),
                cmd_redacted: cmd.into(),
                source: HeavyCommandSource::Hook,
                started_at: 1,
            })
            .unwrap()
    };
    let (before, after) = (row("cargo build"), row("cargo test"));
    let gate = seed.control.heavy.get().unwrap();
    // The reaper's on_released captured the ledger while the term was valid.
    let queued = gate.database.read().repository().unwrap();
    assert_eq!(
        queued.mark_target("s", "cargo build", "remote", None),
        Ok(true)
    );
    assert_eq!(target_of(&env, before).as_deref(), Some("remote"));

    // Lease lost, another host takes over; the queued release runs late.
    seed.detach_term_database();
    set_term(&env, 8, "b");
    assert!(queued
        .mark_target("s", "cargo test", "remote", Some("forced"))
        .is_err());
    // The successor's ledger keeps the column default.
    assert_eq!(target_of(&env, after).as_deref(), Some("local"));
}

async fn post(router: &Router, path: &str, token: &str, value: Value) -> (u16, Value) {
    let req = Request::post(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::from(value.to_string()))
        .unwrap();
    let response = router.clone().oneshot(req).await.unwrap();
    (
        response.status().as_u16(),
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 16).await.unwrap()).unwrap(),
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
    let one = routes(&seed, &db, &writer(&env), "one".into());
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
    let two = routes(&seed, &db, &writer(&env), "two".into());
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
    let _router = routes(&seed, &db, &writer(&env), "one".into());
    let gate = seed.control.heavy.get().unwrap();
    assert!(gate.database.read().database.upgrade().is_some());
    // A lingering term thread still holds the Database after the lease is lost.
    let lingering = db.database();
    seed.detach_term_database();
    assert!(gate.database.read().database.upgrade().is_none());
    drop(lingering);
}
