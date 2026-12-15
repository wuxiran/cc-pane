use cc_panes_api::control::fixtures::UPLINKS;
use cc_panes_api::control::{ControlDownlink, HostRole, OrchestratorHostState};
use futures_util::FutureExt;
use serde_json::json;

use super::*;
use crate::ui_provider::{DirectedQueue, DirectedReceiver};

fn connection(
    control: &OrchestratorControl,
    is_desktop: bool,
) -> (ControlConnection, DirectedReceiver) {
    connection_with(control, is_desktop, 8)
}

fn connection_with(
    control: &OrchestratorControl,
    is_desktop: bool,
    capacity: usize,
) -> (ControlConnection, DirectedReceiver) {
    let conn_id = control.providers().next_connection_id();
    let (queue, rx) = DirectedQueue::channel(conn_id, capacity);
    (
        ControlConnection {
            conn_id,
            is_desktop,
            queue,
        },
        rx,
    )
}

fn drain_one(control: &OrchestratorControl, rx: &mut DirectedReceiver) -> Option<String> {
    rx.next(control.providers()).now_or_never().flatten()
}

const HELLO: &str = r#"{"type":"uiProviderHello","protocol":1,"instanceId":"app-a","capabilities":["ui_provider_v1","ui_call_handshake_v1"]}"#;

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
        assert_eq!(
            control.handle_text(&conn, golden.json),
            UplinkOutcome::Handled,
            "{} fell through to the legacy parser",
            golden.file
        );
    }
}

#[test]
fn legacy_and_broken_frames_fall_through_to_the_legacy_parser() {
    let control = OrchestratorControl::default();
    let (conn, _rx) = connection(&control, true);
    assert_eq!(
        control.handle_text(&conn, r#"{"type":"hiddenSessions","sessions":[]}"#),
        UplinkOutcome::NotMine
    );
    assert_eq!(
        control.handle_text(&conn, "not json"),
        UplinkOutcome::NotMine
    );
    assert_eq!(
        control.handle_text(&conn, r#"{"type":"uiResult"}"#),
        UplinkOutcome::NotMine
    );
    assert_eq!(control.providers().provider_count(), 0);
}

#[test]
fn hello_on_a_desktop_connection_registers_and_queues_welcome() {
    let control = OrchestratorControl::default();
    let (conn, mut rx) = connection(&control, true);
    assert_eq!(control.handle_text(&conn, HELLO), UplinkOutcome::Handled);
    assert_eq!(
        control.providers().primary_instance().as_deref(),
        Some("app-a")
    );
    let welcome = ControlDownlink::parse(&drain_one(&control, &mut rx).unwrap())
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
    assert_eq!(
        control.handle_text(&conn, HELLO),
        UplinkOutcome::Handled,
        "consumed, just not acted on"
    );
    assert_eq!(control.providers().provider_count(), 0);
    assert!(
        drain_one(&control, &mut rx).is_none(),
        "no welcome for a web connection"
    );
}

/// review 建议项 4：welcome 入不了队的 hello 要求关闭连接，且不改变 primary。
#[test]
fn hello_whose_welcome_cannot_be_queued_closes_the_connection() {
    let control = OrchestratorControl::default();
    let (a, _ra) = connection(&control, true);
    let (b, _rb) = connection_with(&control, true, 1);
    control.handle_text(&a, &hello_text("app-a"));
    // b 的队列（容量 1）被它的第一个 welcome 占满，且写端没有出队。
    assert_eq!(
        control.handle_text(&b, &hello_text("app-b")),
        UplinkOutcome::Handled
    );
    control.handle_text(&a, &hello_text("app-a"));
    assert_eq!(
        control.handle_text(&b, &hello_text("app-b")),
        UplinkOutcome::Close
    );
    assert_eq!(
        control.providers().primary_instance().as_deref(),
        Some("app-a")
    );
    assert_eq!(control.providers().provider_count(), 1);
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
fn pending_launch_is_replayed_to_a_promoted_primary_until_ack() {
    let control = OrchestratorControl::default();
    let (a, mut ra) = connection(&control, true);
    let (b, mut rb) = connection(&control, true);
    control.handle_text(&a, &hello_text("app-a"));
    control.handle_text(&b, &hello_text("app-b"));
    drain_one(&control, &mut ra).unwrap();
    drain_one(&control, &mut rb).unwrap();
    control
        .outbox()
        .push("s", json!({"sessionId":"s","daemonLaunch":true}));
    control.replay_pending_launches();
    assert!(drain_one(&control, &mut ra).is_none());
    assert!(drain_one(&control, &mut rb).is_some());
    control.connection_closed(&b);
    let replay = drain_one(&control, &mut ra).unwrap();
    let Some(ControlDownlink::OrchestratorEvent(event)) = ControlDownlink::parse(&replay).unwrap()
    else {
        panic!("promoted desktop did not get an event");
    };
    assert_eq!(event.event, "orchestrator-launch-task");
    assert_eq!(
        event.payload,
        json!({"sessionId":"s","daemonLaunch":true,"replayed":true})
    );
    control.handle_text(&a, r#"{"type":"launchAck","sessionId":"s","tabId":"t"}"#);
    control.replay_pending_launches();
    assert!(drain_one(&control, &mut ra).is_none());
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
