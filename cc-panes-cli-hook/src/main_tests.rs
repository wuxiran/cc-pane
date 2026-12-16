use super::*;

#[test]
fn session_end_clear_and_prompt_input_exit_skip_both_report_channels() {
    assert!(!should_dispatch_event(
        "session-end",
        r#"{"reason":"clear"}"#
    ));
    assert!(!should_dispatch_event(
        "session-end",
        r#"{"reason":"prompt_input_exit"}"#,
    ));
}

#[test]
fn session_end_logout_missing_reason_and_invalid_json_remain_fail_open() {
    assert!(should_dispatch_event(
        "session-end",
        r#"{"reason":"logout"}"#,
    ));
    assert!(should_dispatch_event(
        "session-end",
        r#"{"reason":"other"}"#,
    ));
    assert!(should_dispatch_event(
        "session-end",
        r#"{"session_id":"s1"}"#
    ));
    assert!(should_dispatch_event("session-end", "not-json"));
}

#[test]
fn reason_filter_does_not_affect_other_events() {
    assert!(should_dispatch_event("turn-end", r#"{"reason":"clear"}"#,));
}

// waiting-input 噪声过滤：例行/闲置类通知不得上报（grok 误报根因，2026-08）。
#[test]
fn waiting_input_drops_grok_routine_tool_permission_notice() {
    assert!(!should_dispatch_event(
        "waiting-input",
        r#"{"message":"Tool permission requested"}"#,
    ));
    assert!(!should_dispatch_event(
        "waiting-input",
        r#"{"message":"  tool permission requested  "}"#,
    ));
}

#[test]
fn waiting_input_drops_idle_prompt_and_composer_texts() {
    assert!(!should_dispatch_event(
        "waiting-input",
        r#"{"notificationType":"idle_prompt","message":"Claude is waiting for your input"}"#,
    ));
    assert!(!should_dispatch_event(
        "waiting-input",
        r#"{"notification_type":"idle_prompt","message":"whatever"}"#,
    ));
    assert!(!should_dispatch_event(
        "waiting-input",
        r#"{"message":"Type your message or ask a side question"}"#,
    ));
}

#[test]
fn waiting_input_real_permission_requests_remain_fail_open() {
    assert!(should_dispatch_event(
        "waiting-input",
        r#"{"notificationType":"permission_prompt","message":"Claude needs your permission to use Bash"}"#,
    ));
    assert!(should_dispatch_event("waiting-input", "not-json"));
    assert!(should_dispatch_event("waiting-input", r#"{}"#));
}
