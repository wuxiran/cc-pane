use super::*;
use crate::ui_provider::{DirectedQueue, DirectedReceiver};
use cc_panes_api::control::UiProviderHello;
use futures_util::FutureExt;

pub(super) fn desktop(
    control: &OrchestratorControl,
    conn: u64,
    capacity: usize,
) -> DirectedReceiver {
    let (queue, rx) = DirectedQueue::channel(conn, capacity);
    let hello:UiProviderHello=serde_json::from_value(serde_json::json!({
        "instanceId":format!("desk-{conn}"),"protocol":1,"capabilities":["ui_provider_v1","ui_call_handshake_v1","host_events_v1"],"appVersion":"test","orchestratorProtocol":1
    })).unwrap();
    control
        .providers()
        .register(conn, &hello, &queue, &control.host_state())
        .unwrap();
    rx
}
pub(super) fn next(rx: &mut DirectedReceiver, control: &OrchestratorControl) -> String {
    rx.next(control.providers())
        .now_or_never()
        .unwrap()
        .unwrap()
}
pub(super) fn ask(notifier: &DaemonNotifier) {
    let req=serde_json::from_value(serde_json::json!({
        "title":"Workflow approval needed","kind":"workflow_approval","dedupeKey":"workflow_approval:w:1","body":"private detail"
    })).unwrap();
    notifier.trigger(req).unwrap();
}

#[test]
fn approval_is_summarized_once_after_failed_write_then_primary_promotion() {
    let control = Arc::new(OrchestratorControl::default());
    let notifier = DaemonNotifier(control.clone());
    let providers = control.providers();
    ask(&notifier);
    ask(&notifier);
    control.notices.offline_exit(providers, "one");
    notifier.session_exited("one", 0, None);
    let mut standby = desktop(&control, 1, 2);
    let mut active = desktop(&control, 2, 2);
    control.notices.flush(providers);
    let _welcome = next(&mut active, &control);
    let lost = next(&mut active, &control);
    assert!(!lost.contains("private detail"));
    providers.unregister(2);
    control.notices.disconnected(2, providers);
    let _welcome = next(&mut standby, &control);
    let replay = next(&mut standby, &control);
    assert_eq!(lost, replay);
    let Some(ControlDownlink::OrchestratorEvent(event)) = ControlDownlink::parse(&replay).unwrap()
    else {
        panic!("digest expected")
    };
    assert_eq!(event.payload["latest"], "Workflow approval needed");
    assert_eq!(event.payload["count"], 2);
    control.notices.written(2, &lost, providers);
    assert_eq!(control.notices.snapshot().len(), 2);
    control.notices.written(1, &replay, providers);
    ask(&notifier);
    assert!(control.notices.snapshot().is_empty());
    assert!(standby.next(providers).now_or_never().is_none());
}

#[test]
fn full_queue_retries_only_after_room_and_preserves_new_arrivals() {
    let control = Arc::new(OrchestratorControl::default());
    let providers = control.providers();
    let notifier = DaemonNotifier(control.clone());
    control.notices.offline_waiting(providers, "s");
    let mut rx = desktop(&control, 1, 1);
    control.notices.flush(providers);
    let welcome = next(&mut rx, &control);
    control.notices.written(1, &welcome, providers);
    notifier.waiting_input("s", None);
    let first = next(&mut rx, &control);
    control.notices.written(1, &first, providers);
    assert_eq!(control.notices.snapshot()[0].count, 1);
    let second = next(&mut rx, &control);
    control.notices.written(1, &second, providers);
    assert!(control.notices.snapshot().is_empty());
}
