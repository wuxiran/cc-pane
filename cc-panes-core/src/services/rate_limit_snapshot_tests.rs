use super::*;
use serde_json::json;

/// 截自 Codex CLI 0.13x 的真实 rollout 行（数值保留，无隐私字段）。
const CURRENT_FIXTURE: &str = r#"{"timestamp":"2026-11-06T00:53:50.319Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":3113355,"cached_input_tokens":3003136,"output_tokens":14226,"total_tokens":3127581},"model_context_window":828400},"rate_limits":{"limit_id":"codex","limit_name":null,"primary":{"used_percent":35.0,"window_minutes":10080,"resets_at":1794212338},"secondary":null,"credits":{"has_credits":false,"unlimited":false,"balance":"0"},"individual_limit":null,"spend_control_reached":null,"plan_type":"pro","rate_limit_reached_type":null}}}"#;

/// 旧版 Codex：5 小时 + 每周两个窗口，重置时间是相对秒数。
const LEGACY_FIXTURE: &str = r#"{"timestamp":"2025-09-10T08:00:00.000Z","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"primary":{"used_percent":12.5,"window_minutes":300,"resets_in_seconds":3600},"secondary":{"used_percent":40,"window_minutes":10080,"resets_in_seconds":86400}}}}"#;

#[test]
fn current_codex_payload_uses_absolute_reset_time() {
    let event: Value = serde_json::from_str(CURRENT_FIXTURE).unwrap();
    let snapshot = codex_rate_limits_from_event(&event).unwrap();
    assert_eq!(snapshot.source, CODEX_SESSION_LOG_SOURCE);
    assert_eq!(snapshot.plan_type.as_deref(), Some("pro"));
    assert_eq!(snapshot.limit_reached_type, None);
    assert_eq!(snapshot.observed_at, Some(1_793_926_430_319));
    assert_eq!(
        snapshot.windows,
        vec![RateLimitWindow {
            slot: "primary".into(),
            used_percent: 35.0,
            window_minutes: Some(10080),
            resets_at: Some(1_794_212_338_000),
        }]
    );
}

#[test]
fn legacy_codex_payload_resolves_relative_reset_time() {
    let event: Value = serde_json::from_str(LEGACY_FIXTURE).unwrap();
    let snapshot = codex_rate_limits_from_event(&event).unwrap();
    let at = snapshot.observed_at.unwrap();
    assert_eq!(snapshot.windows.len(), 2);
    assert_eq!(snapshot.windows[0].window_minutes, Some(300));
    assert_eq!(snapshot.windows[0].resets_at, Some(at + 3_600_000));
    assert_eq!(snapshot.windows[1].slot, "secondary");
    assert_eq!(snapshot.windows[1].used_percent, 40.0);
    assert_eq!(snapshot.windows[1].resets_at, Some(at + 86_400_000));
}

#[test]
fn relative_reset_without_event_time_is_unknown() {
    let snapshot = parse_codex_rate_limits(
        &json!({"primary": {"used_percent": 10, "resets_in_seconds": 60}}),
        None,
    )
    .unwrap();
    assert_eq!(snapshot.windows[0].resets_at, None);
    assert_eq!(snapshot.windows[0].window_minutes, None);
}

#[test]
fn reached_limit_and_overflow_are_reported_as_given() {
    let snapshot = parse_codex_rate_limits(
        &json!({
            "primary": {"used_percent": 104.2, "window_minutes": 300, "resets_at": 1},
            "rate_limit_reached_type": "primary",
        }),
        None,
    )
    .unwrap();
    assert_eq!(snapshot.windows[0].used_percent, 100.0);
    assert_eq!(snapshot.limit_reached_type.as_deref(), Some("primary"));
}

#[test]
fn empty_or_unrelated_payloads_yield_nothing() {
    assert!(parse_codex_rate_limits(&json!(null), None).is_none());
    assert!(parse_codex_rate_limits(&json!({"primary": null, "secondary": null}), None).is_none());
    assert!(parse_codex_rate_limits(&json!({"primary": {"used_percent": "x"}}), None).is_none());
    assert!(parse_codex_rate_limits(&json!({"primary": {"used_percent": -1}}), None).is_none());
    let other = json!({"type": "event_msg", "payload": {"type": "agent_message", "rate_limits": {"primary": {"used_percent": 1}}}});
    assert!(codex_rate_limits_from_event(&other).is_none());
}
