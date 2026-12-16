use super::*;

#[test]
fn status_tracks_permits_without_waiting_for_a_phase_change() {
    let link = HostLink::default();
    let gate = super::super::gate::InflightGate::new();
    link.observe_gate(&gate);
    gate.open();
    let user = gate.enter().unwrap();
    let queue = gate.enter().unwrap();
    gate.close();
    assert_eq!(link.detail().inflight_launches, 2);
    drop(queue);
    assert_eq!(link.detail().inflight_launches, 1);
    drop(user);
    assert_eq!(link.detail().inflight_launches, 0);
}

#[test]
fn automation_scheduling_defers_to_pre_s14_desktops() {
    let link = HostLink::default();
    assert!(link.may_schedule_automations());
    link.connection_opened(1, true);
    assert!(!link.may_schedule_automations());
    link.hello_with_services(1, 1, true, true, true, true);
    assert!(link.may_schedule_automations());
    link.connection_opened(2, true);
    link.hello(2, 1, true, true);
    assert!(link.may_drive());
    assert!(!link.may_schedule_automations());
    link.connection_closed(2);
    assert!(link.may_schedule_automations());
    link.hello(1, 1, true, true);
    assert!(!link.may_schedule_automations());
}

#[test]
fn desktops_are_classified_by_hello_and_age() {
    let link = HostLink::default();
    let timeout = Duration::from_secs(5);
    link.connection_opened(1, true);
    link.connection_opened(2, true);
    link.connection_opened(3, false);
    link.hello(2, 1, true, false);
    link.hello(3, 9, true, false); // web 连接：没登记，hello 不算
    let now = Instant::now();
    let (view, deadline) = link.desktops(now, timeout);
    assert_eq!(view.awaiting_hello, 1);
    assert_eq!(view.legacy, 0);
    assert_eq!(view.newest_protocol, Some(1));
    assert!(deadline.is_some());

    let (later, _) = link.desktops(now + timeout + Duration::from_millis(1), timeout);
    assert_eq!(
        later.legacy, 1,
        "no hello past the timeout = legacy desktop"
    );

    link.connection_closed(1);
    let (closed, deadline) = link.desktops(now + timeout * 2, timeout);
    assert_eq!(closed.legacy, 0);
    assert_eq!(deadline, None);
}

/// S7 首版 / S8a 之前的桌面在 `auto` 下也发 hello，但会无条件起自己的监听：没声明
/// `host_coordination_v1` 的 hello 立即按旧桌面算，不等超时。
#[test]
fn a_hello_without_host_coordination_counts_as_a_legacy_desktop() {
    let link = HostLink::default();
    let timeout = Duration::from_secs(5);
    link.connection_opened(1, true);
    link.hello(1, 9, false, false);
    let (view, deadline) = link.desktops(Instant::now(), timeout);
    assert_eq!(view.legacy, 1);
    assert_eq!(view.awaiting_hello, 0);
    assert_eq!(view.newest_protocol, None, "its protocol is not a vote");
    assert_eq!(deadline, None);
}

#[test]
fn changes_bump_the_generation() {
    let link = HostLink::default();
    let rx = link.subscribe();
    let before = *rx.borrow();
    link.connection_opened(7, true);
    link.hello(7, 1, true, false);
    link.request_handover();
    link.connection_closed(7);
    assert_eq!(*rx.borrow(), before + 4);
    link.connection_opened(8, false);
    link.connection_closed(8);
    assert_eq!(
        *rx.borrow(),
        before + 4,
        "non-desktop connections are not tracked"
    );
}

#[test]
fn handover_request_expires_after_the_hold() {
    let link = HostLink::default();
    let hold = Duration::from_secs(30);
    assert!(!link.handover_pending(Instant::now(), hold));
    link.request_handover();
    let now = Instant::now();
    assert!(link.handover_pending(now, hold));
    assert!(!link.handover_pending(now + hold, hold));
}
