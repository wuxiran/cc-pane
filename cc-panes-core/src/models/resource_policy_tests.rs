use super::*;

#[test]
fn memory_notify_bytes_scales_percent_and_zero_is_off() {
    assert_eq!(
        SessionResourcePolicy::memory_notify_bytes_for(0, 1 << 34),
        None
    );
    assert_eq!(SessionResourcePolicy::memory_notify_bytes_for(25, 0), None);
    assert_eq!(
        SessionResourcePolicy::memory_notify_bytes_for(25, 64 * 1024 * 1024 * 1024),
        Some(16 * 1024 * 1024 * 1024)
    );
    assert_eq!(
        SessionResourcePolicy::memory_notify_bytes_for(250, 1000),
        Some(1000)
    );
    // 带水位的策略不是 noop，且旧 payload 缺字段时为 None。
    let policy = SessionResourcePolicy {
        memory_notify_bytes: Some(1),
        ..SessionResourcePolicy::disabled()
    };
    assert!(!policy.is_noop());
    let legacy: SessionResourcePolicy =
        serde_json::from_str(r#"{"lowerPriority":false,"cpuWeight":null}"#).unwrap();
    assert_eq!(legacy.memory_notify_bytes, None);
    assert!(!serde_json::to_string(&legacy)
        .unwrap()
        .contains("memoryNotifyBytes"));
}

#[test]
fn job_memory_warning_recovers_below_80_percent() {
    let warning = JobMemoryWarning {
        bytes: 1200,
        limit_bytes: 1000,
        at: 1,
    };
    assert!(!warning.recovered_by(1000));
    assert!(!warning.recovered_by(800));
    assert!(warning.recovered_by(799));
    let json = serde_json::to_value(warning).unwrap();
    assert_eq!(json["limitBytes"], 1000);
}

#[test]
fn default_lowers_priority_without_touching_cpu() {
    let policy = SessionResourcePolicy::default();
    assert!(policy.lower_priority);
    assert_eq!(policy.cpu_weight, None);
    assert_eq!(policy.cgroup_cpu_weight(), None);
    assert!(!policy.is_noop());
}

#[test]
fn disabled_is_noop() {
    assert!(SessionResourcePolicy::disabled().is_noop());
}

#[test]
fn neutral_weight_is_treated_as_unset() {
    // 中性值等同于不设：避免为"什么都不改"白发一次系统调用。
    let policy = SessionResourcePolicy {
        lower_priority: false,
        cpu_weight: Some(CPU_WEIGHT_NEUTRAL),
        eco_qos: false,
        memory_notify_bytes: None,
    };
    assert_eq!(policy.effective_cpu_weight(), None);
    assert!(policy.is_noop());
}

#[test]
fn eco_qos_alone_is_not_noop_and_defaults_off_for_old_payloads() {
    let policy = SessionResourcePolicy {
        lower_priority: false,
        cpu_weight: None,
        eco_qos: true,
        memory_notify_bytes: None,
    };
    assert!(!policy.is_noop());

    // 0.12.21 的 daemon/app 互发的策略没有 ecoQos 字段，必须能反序列化且为 false。
    let legacy: SessionResourcePolicy =
        serde_json::from_str(r#"{"lowerPriority":true,"cpuWeight":3}"#).unwrap();
    assert!(legacy.lower_priority);
    assert_eq!(legacy.cpu_weight, Some(3));
    assert!(!legacy.eco_qos);
}

#[test]
fn resource_policy_status_flattens_outcome_and_tolerates_missing_fields() {
    let policy = SessionResourcePolicy {
        lower_priority: true,
        cpu_weight: Some(2),
        eco_qos: true,
        memory_notify_bytes: None,
    };
    let status = ResourcePolicyStatus::from_outcome(&PolicyOutcome::degraded("x"), &policy);
    assert_eq!(status.outcome, PolicyOutcomeKind::Degraded);
    assert_eq!(status.reason.as_deref(), Some("x"));
    assert!(status.lower_priority && status.eco_qos);
    assert_eq!(status.cpu_weight, Some(2));

    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(json["outcome"], "degraded");
    assert_eq!(json["lowerPriority"], true);
    assert_eq!(json["ecoQos"], true);

    let minimal: ResourcePolicyStatus = serde_json::from_str(r#"{"outcome":"applied"}"#).unwrap();
    assert_eq!(minimal.outcome, PolicyOutcomeKind::Applied);
    assert!(minimal.reason.is_none());
    assert!(!minimal.lower_priority);
    assert!(!minimal.wsl_scope, "old daemon payload has no wslScope");
    assert!(
        serde_json::to_value(&minimal)
            .unwrap()
            .get("wslScope")
            .is_none(),
        "false is omitted from the payload"
    );
    let scoped: ResourcePolicyStatus =
        serde_json::from_str(r#"{"outcome":"applied","wslScope":true}"#).unwrap();
    assert!(scoped.wsl_scope);

    let unsupported = ResourcePolicyStatus::unsupported("daemon too old");
    assert_eq!(unsupported.outcome, PolicyOutcomeKind::Unsupported);
    assert_eq!(unsupported.reason.as_deref(), Some("daemon too old"));
}

#[test]
fn out_of_range_weight_is_clamped_not_rejected() {
    let low = SessionResourcePolicy {
        lower_priority: false,
        cpu_weight: Some(0),
        eco_qos: false,
        memory_notify_bytes: None,
    };
    assert_eq!(low.effective_cpu_weight(), Some(CPU_WEIGHT_MIN));

    let high = SessionResourcePolicy {
        lower_priority: false,
        cpu_weight: Some(200),
        eco_qos: false,
        memory_notify_bytes: None,
    };
    assert_eq!(high.effective_cpu_weight(), Some(CPU_WEIGHT_MAX));
}

#[test]
fn cgroup_weight_maps_neutral_to_100() {
    // 本刻度 5 → cgroup 100，两边中性值必须对齐，否则默认配置就已经在偏袒。
    let scaled = SessionResourcePolicy {
        lower_priority: false,
        cpu_weight: Some(4),
        eco_qos: false,
        memory_notify_bytes: None,
    }
    .cgroup_cpu_weight();
    assert_eq!(scaled, Some(80));
    assert_eq!(u16::from(CPU_WEIGHT_NEUTRAL) * CGROUP_WEIGHT_SCALE, 100);
}

#[test]
fn nice_increment_follows_lower_priority() {
    assert_eq!(SessionResourcePolicy::default().nice_increment(), Some(5));
    assert_eq!(SessionResourcePolicy::disabled().nice_increment(), None);
}
