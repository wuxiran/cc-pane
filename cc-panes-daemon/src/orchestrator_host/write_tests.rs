use super::{host, request, stop, Env, WAIT};
use crate::ws_emitter::WsEmitter;
use cc_panes_core::constants::events as EV;
use cc_panes_core::events::EventEmitter;
use cc_panes_core::models::task_binding::{TaskBinding, TaskBindingStatus};
use cc_panes_core::repository::{OrchestrationWriter, TaskBindingRepository};
use cc_panes_core::services::orchestration_write::{OrchestrationWrite as Write, WRITE_PATH};
use cc_panes_core::services::TaskBindingService;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn client(env: &Env) -> TaskBindingService {
    TaskBindingService::new(Arc::new(TaskBindingRepository::with_writer(
        env.desktop_db.clone(),
        OrchestrationWriter::managed(env.data_dir()),
    )))
}

fn create(session: &str) -> Write {
    Write::Create(
        serde_json::from_value(json!({
            "title": "test", "projectPath": "/tmp/project", "sessionId": session
        }))
        .unwrap(),
    )
}

#[tokio::test]
async fn only_the_host_commits_ui_and_companion_mutations() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let desktop = client(&env);
    let web = client(&env);
    // A terminal MCP credential is never a desktop / companion credential.
    let reply = request(
        port,
        "POST",
        WRITE_PATH,
        &[("Authorization", &format!("Bearer {token}"))],
        Some(&serde_json::to_value(create("reject")).unwrap()),
    )
    .await;
    assert_eq!(reply.status, 401);
    assert!(desktop.find_by_session_id("reject").unwrap().is_none());

    let binding: TaskBinding = desktop.submit_write(create("s1")).await.unwrap();
    assert!(
        web.delete(&binding.id).is_err(),
        "raw non-host write blocked"
    );
    let patch = |key: &str| Write::Patch(binding.id.clone(), json!({"metadata":{(key):1}}));
    let (a, b) = tokio::join!(
        desktop.submit_write::<TaskBinding>(patch("desktop")),
        web.submit_write::<TaskBinding>(patch("web"))
    );
    a.unwrap();
    b.unwrap();
    let row = desktop.get(&binding.id).unwrap().unwrap();
    assert_eq!(row.metadata, Some(json!({"desktop": 1, "web": 1})));
    running.gate.close();
    assert!(web
        .submit_write::<bool>(Write::Delete(binding.id.clone()))
        .await
        .is_err());
    stop(running).await;
    assert!(desktop
        .submit_write::<bool>(Write::Delete(binding.id.clone()))
        .await
        .is_err());
    assert!(web.get(&binding.id).unwrap().is_some());
}

#[tokio::test]
async fn daemon_exit_tee_persists_without_subscribers_and_clears_launch_outbox() {
    let env = Env::new();
    let (running, _, _) = host(&env).await;
    let emitter = WsEmitter::new();
    emitter.set_exit_control(&running.control);
    let desktop = client(&env);
    for (session, event, expected) in [("a", EV::SESSION_KILLED, -1), ("b", EV::TERMINAL_EXIT, 3)] {
        let binding: TaskBinding = desktop.submit_write(create(session)).await.unwrap();
        running.control.outbox().push(session, json!({}));
        emitter
            .emit(event, json!({"sessionId":session, "exitCode":3}))
            .unwrap();
        assert!(running.control.outbox().list().is_empty());
        tokio::time::timeout(WAIT, async {
            loop {
                let row = desktop.get(&binding.id).unwrap().unwrap();
                if row.exit_code == Some(expected) {
                    assert_eq!(row.status, TaskBindingStatus::Failed);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("exit persisted");
    }
    stop(running).await;
}

#[tokio::test]
async fn exit_during_handover_is_applied_by_the_next_term() {
    use super::super::supervisor::HostPhase;
    use super::super::supervisor_tests::{until, wait_hosting};
    let env = Env::new();
    let (mut running, _, _) = host(&env).await;
    let emitter = WsEmitter::new();
    emitter.set_exit_control(&running.control);
    let client = client(&env);
    let binding: TaskBinding = client.submit_write(create("handover")).await.unwrap();
    let in_flight = running.gate.enter().unwrap();
    running.control.host_link().request_handover();
    until(&mut running.status, "draining", |s| {
        matches!(s.phase, HostPhase::Draining { .. })
    })
    .await;
    emitter
        .emit(EV::SESSION_KILLED, json!({"sessionId":"handover"}))
        .unwrap();
    emitter
        .emit(
            EV::TERMINAL_EXIT,
            json!({"sessionId":"handover", "exitCode":41}),
        )
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(client.get(&binding.id).unwrap().unwrap().exit_code, None);
    drop(in_flight);
    wait_hosting(&mut running.status).await;
    tokio::time::timeout(WAIT, async {
        while client.get(&binding.id).unwrap().unwrap().exit_code != Some(41) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("replayed on next term");
    stop(running).await;
}
