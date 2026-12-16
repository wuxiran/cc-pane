use super::*;

#[test]
fn higher_priority_source_wins() {
    assert!(should_retain_incoming(
        Some("rollout-scan"),
        Some("a"),
        "osc-title",
        "b"
    ));
    assert!(!should_retain_incoming(
        Some("osc-title"),
        Some("a"),
        "rollout-scan",
        "b"
    ));
}

/// 重复投递同一条事件必须是 no-op——这正是补拉幂等性的地基。
#[test]
fn identical_event_is_not_retained_again() {
    assert!(!should_retain_incoming(
        Some("issued"),
        Some("resume-1"),
        "issued",
        "resume-1"
    ));
}

#[test]
fn same_priority_different_value_replaces() {
    assert!(should_retain_incoming(
        Some("issued"),
        Some("resume-1"),
        "osc-title",
        "resume-2"
    ));
}

#[test]
fn missing_existing_always_retains() {
    assert!(should_retain_incoming(None, None, "rescue", "resume-1"));
}

#[test]
fn pi_session_file_has_backfill_priority() {
    assert_eq!(
        source_priority("pi-session-file"),
        source_priority("backfill")
    );
    assert!(!should_replace_source(Some("issued"), "pi-session-file"));
}

/// 适配器声明的每种扫描来源都要在优先级表里，否则落库时会被当成未知来源（0）。
#[test]
fn every_declared_session_store_has_scan_priority() {
    for store in cc_cli_adapters::SessionStore::ALL {
        assert_eq!(source_priority(store.source()), 10, "{}", store.source());
    }
}

#[test]
fn cursor_chat_scan_matches_rollout_scan_priority() {
    assert_eq!(
        source_priority("cursor-chat-scan"),
        source_priority("rollout-scan")
    );
    assert!(!should_replace_source(Some("issued"), "cursor-chat-scan"));
}

#[test]
fn freehand_session_scan_matches_rollout_scan_priority() {
    assert_eq!(
        source_priority("freehand-session-scan"),
        source_priority("rollout-scan")
    );
    assert!(!should_replace_source(
        Some("issued"),
        "freehand-session-scan"
    ));
}

#[test]
fn session_start_hook_wins_over_delayed_issued_or_scan_but_manual_wins_over_hook() {
    assert!(source_priority("hook") > source_priority("issued"));
    assert!(source_priority("hook") > source_priority("rollout-scan"));
    assert!(source_priority("manual") > source_priority("hook"));
    assert!(!should_retain_incoming(
        Some("hook"),
        Some("new"),
        "issued",
        "old"
    ));
    assert!(!should_retain_incoming(
        Some("hook"),
        Some("new"),
        "rollout-scan",
        "old"
    ));
    assert!(should_retain_incoming(
        Some("hook"),
        Some("new"),
        "manual",
        "manual-id"
    ));
}
