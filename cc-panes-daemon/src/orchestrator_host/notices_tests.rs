use super::*;
#[test]
fn offline_notifications_are_bounded_and_aggregate_by_key() {
    let control = Arc::new(OrchestratorControl::default());
    let notifier = DaemonNotifier(control.clone());
    control.notices.offline_exit(control.providers(), "short");
    control.notices.offline_exit(control.providers(), "short");
    assert_eq!(control.snapshot().pending_notifications[0].count, 1);
    for i in 0..70 {
        notifier.waiting_input(&i.to_string(), None);
    }
    notifier.waiting_input("21", None);
    let pending = control.snapshot().pending_notifications;
    assert_eq!(pending.len(), 50);
    assert_eq!(pending[0].dedupe_key, "waiting:20");
    assert_eq!(pending[49].count, 2);
    let (queue, mut rx) = crate::ui_provider::DirectedQueue::channel(1, 4);
    let hello:cc_panes_api::control::UiProviderHello=serde_json::from_value(serde_json::json!({
        "instanceId":"desk","protocol":1,"capabilities":["ui_provider_v1","ui_call_handshake_v1","host_events_v1"],"appVersion":"test","orchestratorProtocol":1
    })).unwrap();
    control
        .providers()
        .register(1, &hello, &queue, &control.host_state())
        .unwrap();
    control.notices.flush(control.providers());
    assert_eq!(control.notices.snapshot().len(), 50);
    use futures_util::FutureExt;
    for _ in 0..2 {
        let frame = rx
            .next(control.providers())
            .now_or_never()
            .unwrap()
            .unwrap();
        control.notices.written(1, &frame, control.providers());
    }
    control.notices.offline_exit(control.providers(), "online");
    assert!(control.snapshot().pending_notifications.is_empty());
}
