use super::*;

fn config(slots: u32, timeout_secs: u64) -> GateConfig {
    GateConfig {
        enabled: true,
        slots,
        timeout: Duration::from_secs(timeout_secs),
    }
}

fn request(session: &str) -> AcquireRequest {
    AcquireRequest {
        session_id: session.to_string(),
        cmd_normalized: "cargo build".to_string(),
        priority: 1,
    }
}

fn granted(outcome: AcquireOutcome) -> Lease {
    match outcome {
        AcquireOutcome::Granted(lease) => lease,
        other => panic!("expected Granted, got {other:?}"),
    }
}

#[test]
fn disabled_gate_passes_through_without_touching_state() {
    let mut gate = HeavyJobGate::new(GateConfig::disabled());
    let now = Instant::now();
    assert_eq!(
        gate.acquire(now, request("a")),
        AcquireOutcome::Passthrough("gate disabled".to_string())
    );
    let snapshot = gate.snapshot(now);
    assert!(snapshot.held.is_empty() && snapshot.queue.is_empty());
}

#[test]
fn grants_up_to_slots_then_queues_with_positions() {
    let mut gate = HeavyJobGate::new(config(1, 300));
    let now = Instant::now();
    let lease = granted(gate.acquire(now, request("a")));
    assert_eq!(lease.target, HeavyRunTarget::Local);
    assert!(!lease.forced);

    assert_eq!(
        gate.acquire(now, request("b")),
        AcquireOutcome::Queued {
            position: 1,
            total: 1
        }
    );
    assert_eq!(
        gate.acquire(now + Duration::from_secs(1), request("c")),
        AcquireOutcome::Queued {
            position: 2,
            total: 2
        }
    );
    // 再轮询不重复入队
    assert_eq!(
        gate.acquire(now + Duration::from_secs(2), request("b")),
        AcquireOutcome::Queued {
            position: 1,
            total: 2
        }
    );
    assert_eq!(gate.queue_positions().get("c"), Some(&(2, 2)));
}

#[test]
fn one_lease_per_session_second_request_passes_through() {
    let mut gate = HeavyJobGate::new(config(4, 300));
    let now = Instant::now();
    granted(gate.acquire(now, request("a")));
    assert!(matches!(
        gate.acquire(now, request("a")),
        AcquireOutcome::Passthrough(_)
    ));
    assert_eq!(gate.held_leases().len(), 1);
}

#[test]
fn release_hands_slot_to_head_of_queue_fifo() {
    let mut gate = HeavyJobGate::new(config(1, 300));
    let now = Instant::now();
    let lease = granted(gate.acquire(now, request("a")));
    gate.acquire(now + Duration::from_millis(10), request("b"));
    gate.acquire(now + Duration::from_millis(20), request("c"));

    assert!(gate
        .release(now + Duration::from_secs(5), &lease.id)
        .is_some());
    // 幂等
    assert!(gate
        .release(now + Duration::from_secs(5), &lease.id)
        .is_none());
    // b 已挂起授予；c 仍排第一（队列总长 1）
    assert_eq!(gate.queue_positions().get("c"), Some(&(1, 1)));
    assert!(gate.snapshot(now).held[0].pending_pickup);
    let lease_b = granted(gate.acquire(now + Duration::from_secs(6), request("b")));
    assert_eq!(lease_b.session_id, "b");
    assert_eq!(
        gate.acquire(now + Duration::from_secs(6), request("c")),
        AcquireOutcome::Queued {
            position: 1,
            total: 1
        }
    );
}

#[test]
fn priority_zero_jumps_queue_but_not_held_slots() {
    let mut gate = HeavyJobGate::new(config(1, 300));
    let now = Instant::now();
    let lease = granted(gate.acquire(now, request("a")));
    gate.acquire(now + Duration::from_millis(10), request("b"));
    let mut foreground = request("fg");
    foreground.priority = 0;
    assert_eq!(
        gate.acquire(now + Duration::from_millis(20), foreground),
        AcquireOutcome::Queued {
            position: 1,
            total: 2
        }
    );
    assert_eq!(gate.queue_positions().get("b"), Some(&(2, 2)));
    gate.release(now + Duration::from_secs(1), &lease.id);
    let next = granted(gate.acquire(now + Duration::from_secs(1), request("fg")));
    assert_eq!(next.session_id, "fg");
}

#[test]
fn waiter_past_timeout_is_force_granted_on_poll_and_on_reap() {
    let mut gate = HeavyJobGate::new(config(1, 10));
    let now = Instant::now();
    granted(gate.acquire(now, request("a")));
    gate.acquire(now, request("b"));
    gate.acquire(now, request("c"));

    // 轮询路径
    let lease_b = granted(gate.acquire(now + Duration::from_secs(10), request("b")));
    assert!(lease_b.forced);
    assert_eq!(gate.held_leases().len(), 2);

    // reap 路径：c 超时 → 挂起，下一次轮询即到手
    let report = gate.reap(now + Duration::from_secs(11));
    assert_eq!(report.forced, vec!["c".to_string()]);
    let lease_c = granted(gate.acquire(now + Duration::from_secs(11), request("c")));
    assert!(lease_c.forced);
    assert!(gate.queue_positions().is_empty());
}

#[test]
fn reap_drops_silent_leases_and_silent_waiters() {
    let mut gate = HeavyJobGate::new(config(1, 300));
    let now = Instant::now();
    let lease = granted(gate.acquire(now, request("a")));
    gate.acquire(now, request("b"));
    gate.acquire(now + Duration::from_secs(30), request("c"));

    // a 心跳到 30 s；b 之后不再轮询；c 在 30 s 还活着
    assert!(gate.heartbeat(now + Duration::from_secs(30), &lease.id));
    let report = gate.reap(now + Duration::from_secs(61));
    // b 失联出队；a 的最后心跳在 30 s，61 s 时静默 31 s < 60 s，仍持有
    assert_eq!(report.dropped_waiters, vec!["b".to_string()]);
    assert!(report.dropped_leases.is_empty());
    assert_eq!(gate.queue_positions().get("c"), Some(&(1, 1)));
    // c 继续轮询，保持在队
    gate.acquire(now + Duration::from_secs(61), request("c"));

    let report = gate.reap(now + Duration::from_secs(91));
    assert_eq!(report.dropped_leases.len(), 1);
    assert_eq!(report.dropped_leases[0].id, lease.id);
    // 槽位腾出 → c 挂起授予
    assert!(gate.queue_positions().is_empty());
    assert_eq!(gate.snapshot(now).held.len(), 1);
    assert!(!gate.heartbeat(now + Duration::from_secs(92), &lease.id));
}

#[test]
fn toggling_config_live_changes_next_acquire() {
    let mut gate = HeavyJobGate::new(config(1, 300));
    let now = Instant::now();
    granted(gate.acquire(now, request("a")));
    assert!(matches!(
        gate.acquire(now, request("b")),
        AcquireOutcome::Queued { .. }
    ));
    gate.configure(config(2, 300));
    assert!(matches!(
        gate.acquire(now, request("b")),
        AcquireOutcome::Granted(_)
    ));
    gate.configure(GateConfig::disabled());
    assert_eq!(
        gate.acquire(now, request("c")),
        AcquireOutcome::Passthrough("gate disabled".to_string())
    );
}

#[test]
fn snapshot_serializes_target_tag_and_positions() {
    let mut gate = HeavyJobGate::new(config(1, 300));
    let now = Instant::now();
    granted(gate.acquire(now, request("a")));
    gate.acquire(now, request("b"));
    let json = serde_json::to_value(gate.snapshot(now + Duration::from_millis(5))).unwrap();
    assert_eq!(json["held"][0]["target"], "local");
    assert_eq!(json["held"][0]["sessionId"], "a");
    assert_eq!(json["queue"][0]["position"], 1);
    assert_eq!(json["slots"], 1);
    assert_eq!(
        serde_json::to_value(HeavyRunTarget::Local).unwrap(),
        serde_json::json!({ "target": "local" })
    );
}
