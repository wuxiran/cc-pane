use cc_panes_api::control::{ControlDownlink, OrchestratorEvent};
use serde_json::json;

use super::*;

#[test]
fn turn_signals_reach_the_desktop_over_control() {
    let ws = Arc::new(WsEmitter::new());
    let mut control = ws.subscribe_control();
    ControlSessionNotifier::new(ws.clone()).notify_turn_signal("s-1", TurnSignal::Ended);
    let text = control.try_recv().expect("notifier on control");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["type"], "notifier");
    assert_eq!(value["sessionId"], "s-1");
    assert_eq!(
        TurnSignal::parse(value["event"].as_str().unwrap()),
        Some(TurnSignal::Ended)
    );
}

#[test]
fn orchestrator_events_reach_control_subscribers_without_a_session_id() {
    let ws = Arc::new(WsEmitter::new());
    let mut control = ws.subscribe_control();
    let emitter = ControlEventEmitter::new(ws.clone());
    emitter
        .emit("workflow-changed", json!({ "id": "wf-1" }))
        .unwrap();
    let text = control.try_recv().expect("orchestratorEvent on control");
    assert_eq!(
        ControlDownlink::parse(&text).unwrap(),
        Some(ControlDownlink::OrchestratorEvent(OrchestratorEvent {
            event: "workflow-changed".to_string(),
            payload: json!({ "id": "wf-1" }),
        }))
    );
}
