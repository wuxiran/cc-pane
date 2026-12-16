use super::*;
fn status(lower_priority: bool, eco_qos: bool, cpu_weight: Option<u8>) -> ResourcePolicyStatus {
    ResourcePolicyStatus {
        outcome: crate::models::PolicyOutcomeKind::Applied,
        reason: None,
        lower_priority,
        eco_qos,
        cpu_weight,
        wsl_scope: false,
    }
}

/// 审查 #1：拿槽只升不降——已让路 / 已效率模式的会话不动；普通会话只加 lower_priority
/// 且保留权重。
#[test]
fn grant_only_escalates_and_keeps_user_choices() {
    assert_eq!(
        grant_policy(&status(true, false, None)),
        None,
        "already lowered"
    );
    assert_eq!(
        grant_policy(&status(false, true, None)),
        None,
        "eco qos is above"
    );
    assert_eq!(grant_policy(&status(true, true, Some(3))), None);
    assert_eq!(
        grant_policy(&status(false, false, Some(3))),
        Some(SessionResourcePolicy {
            lower_priority: true,
            cpu_weight: Some(3),
            eco_qos: false,
            memory_notify_bytes: None,
        }),
        "normal session: lower priority, weight untouched"
    );

    let escalations = GateEscalations::default();
    assert_eq!(
        escalations.plan_grant("L1", None),
        None,
        "unknown status → hands off"
    );
    assert_eq!(escalations.tracked(), 0);
    assert!(escalations
        .plan_grant("L2", Some(&status(false, true, None)))
        .is_none());
    assert_eq!(
        escalations.tracked(),
        0,
        "nothing to restore when nothing changed"
    );
    assert!(escalations
        .plan_grant("L3", Some(&status(false, false, Some(7))))
        .is_some());
    assert_eq!(escalations.tracked(), 1);
}

/// 审查 #1：归还只在状态仍是门禁设的形状时还原；用户中途改过（效率模式）就不碰。
#[test]
fn release_restores_only_what_the_gate_changed() {
    let escalations = GateEscalations::default();
    escalations.plan_grant("L1", Some(&status(false, false, Some(7))));
    assert_eq!(
        escalations.plan_release("L1", Some(&status(true, false, Some(7)))),
        Some(SessionResourcePolicy {
            lower_priority: false,
            cpu_weight: Some(7),
            eco_qos: false,
            memory_notify_bytes: None,
        })
    );
    assert_eq!(escalations.tracked(), 0, "record consumed");
    assert_eq!(
        escalations.plan_release("L1", Some(&status(true, false, None))),
        None,
        "second release of the same lease is a no-op"
    );

    // 用户在持槽期间切到效率模式：归还不还原
    escalations.plan_grant("L2", Some(&status(false, false, None)));
    assert_eq!(
        escalations.plan_release("L2", Some(&status(true, true, None))),
        None
    );
    assert_eq!(escalations.tracked(), 0);

    // 用户在持槽期间自己把让路关了：也不碰
    escalations.plan_grant("L3", Some(&status(false, false, None)));
    assert_eq!(
        escalations.plan_release("L3", Some(&status(false, false, None))),
        None
    );

    // 归还时看不到状态（会话已退出）：不碰
    escalations.plan_grant("L4", Some(&status(false, false, None)));
    assert_eq!(escalations.plan_release("L4", None), None);

    // 没拿过的租约：不碰
    assert_eq!(
        escalations.plan_release("never", Some(&status(true, false, None))),
        None
    );
}
#[test]
fn overlapping_lease_effects_restore_only_after_last_release() {
    let escalations = GateEscalations::default();
    escalations.begin("s", "old");
    escalations.begin("s", "new");
    assert!(!escalations.finish("s", "old"));
    assert!(escalations.finish("s", "new"));
    assert!(escalations.active.lock().is_empty());
}
