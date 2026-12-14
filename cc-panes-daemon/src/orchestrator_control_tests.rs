use cc_panes_api::control::fixtures::UPLINKS;
use cc_panes_api::control::{ControlDownlink, HostRole, OrchestratorHostState};
use serde_json::json;
use tokio::sync::mpsc;

use super::*;
use crate::ui_provider::DirectedQueue;

fn connection(
    control: &OrchestratorControl,
    is_desktop: bool,
) -> (ControlConnection, mpsc::Receiver<String>) {
    let (queue, rx) = DirectedQueue::channel(8);
    (
        ControlConnection {
            conn_id: control.providers().next_connection_id(),
            is_desktop,
            queue,
        },
        rx,
    )
}

const HELLO: &str = r#"{"type":"uiProviderHello","protocol":1,"instanceId":"app-a","capabilities":["ui_provider_v1"]}"#;

fn hello_text(instance_id: &str) -> String {
    HELLO.replace("app-a", instance_id)
}

#[test]
fn outbox_keeps_order_replaces_in_place_and_removes() {
    let outbox = LaunchOutbox::default();
    outbox.push("s1", json!({ "sessionId": "s1", "v": 1 }));
    outbox.push("s2", json!({ "sessionId": "s2" }));
    outbox.push("s1", json!({ "sessionId": "s1", "v": 2 }));
    let listed = outbox.list();
    assert_eq!(
        listed
            .iter()
            .map(|e| e.session_id.as_str())
            .collect::<Vec<_>>(),
        vec!["s1", "s2"]
    );
    assert_eq!(listed[0].payload["v"], 2);
    assert!(outbox.remove("s1"));
    assert!(!outbox.remove("s1"));
    assert_eq!(outbox.list().len(), 1);
}

#[test]
fn every_uplink_golden_is_consumed_by_the_protocol_handler() {
    let control = OrchestratorControl::default();
    let (conn, _rx) = connection(&control, true);
    for golden in UPLINKS {
        assert!(
            control.handle_text(&conn, golden.json),
            "{} fell through to the legacy parser",
            golden.file
        );
    }
}

#[test]
fn legacy_and_broken_frames_fall_through_to_the_legacy_parser() {
    let control = OrchestratorControl::default();
    let (conn, _rx) = connection(&control, true);
    assert!(!control.handle_text(&conn, r#"{"type":"hiddenSessions","sessions":[]}"#));
    assert!(!control.handle_text(&conn, "not json"));
    assert!(!control.handle_text(&conn, r#"{"type":"uiResult"}"#));
    assert_eq!(control.providers().provider_count(), 0);
}

#[test]
fn hello_on_a_desktop_connection_registers_and_queues_welcome() {
    let control = OrchestratorControl::default();
    let (conn, mut rx) = connection(&control, true);
    assert!(control.handle_text(&conn, HELLO));
    assert_eq!(
        control.providers().primary_instance().as_deref(),
        Some("app-a")
    );
    let welcome = ControlDownlink::parse(&rx.try_recv().unwrap())
        .unwrap()
        .unwrap();
    assert!(matches!(
        welcome,
        ControlDownlink::UiProviderWelcome(w) if w.accepted && w.primary && w.host == HostRole::Vacant
    ));

    control.connection_closed(&conn);
    assert_eq!(control.providers().provider_count(), 0);
}

#[test]
fn hello_on_a_web_connection_is_ignored() {
    let control = OrchestratorControl::default();
    let (conn, mut rx) = connection(&control, false);
    assert!(
        control.handle_text(&conn, HELLO),
        "consumed, just not acted on"
    );
    assert_eq!(control.providers().provider_count(), 0);
    assert!(rx.try_recv().is_err(), "no welcome for a web connection");
}

#[test]
fn launch_ack_only_counts_from_the_primary() {
    let control = OrchestratorControl::default();
    control
        .outbox()
        .push("sess-1", json!({ "sessionId": "sess-1" }));
    let (a, _ra) = connection(&control, true);
    let (b, _rb) = connection(&control, true);
    control.handle_text(&a, &hello_text("app-a"));
    control.handle_text(&b, &hello_text("app-b"));

    let ack = r#"{"type":"launchAck","sessionId":"sess-1","tabId":"t"}"#;
    control.handle_text(&a, ack);
    assert_eq!(control.outbox().list().len(), 1, "non-primary ack ignored");
    control.handle_text(&b, ack);
    assert!(control.outbox().list().is_empty());
}

#[test]
fn snapshot_reflects_host_state_and_outbox() {
    let control = OrchestratorControl::default();
    let empty = control.snapshot();
    assert_eq!(empty.protocol, 1);
    assert_eq!(empty.host, OrchestratorHostState::vacant());
    assert!(empty.pending_launches.is_empty());

    control
        .outbox()
        .push("sess-1", json!({ "sessionId": "sess-1", "taskId": "t1" }));
    let host = OrchestratorHostState {
        role: HostRole::Daemon,
        epoch: Some(2),
        port: Some(47822),
        lifecycle: "ready".to_string(),
    };
    control.set_host_state(host.clone());
    let snapshot = control.snapshot();
    assert_eq!(snapshot.host, host);
    assert_eq!(snapshot.pending_launches.len(), 1);
    assert_eq!(snapshot.pending_launches[0].payload["taskId"], "t1");
}
