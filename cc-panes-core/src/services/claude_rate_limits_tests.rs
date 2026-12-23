use super::*;
use cc_cli_adapters::claude_rate_limits::{write_record, ClaudeRateLimitRecord};
use serde_json::json;
use tempfile::tempdir;

fn record(account: &str, observed_at: i64, five_hour: f64) -> ClaudeRateLimitRecord {
    ClaudeRateLimitRecord {
        account: account.to_string(),
        observed_at,
        rate_limits: json!({
            "five_hour": { "used_percentage": five_hour, "resets_at": 1_738_425_600 },
            "seven_day": { "used_percentage": 41.2, "resets_at": 1_738_857_600 }
        }),
    }
}

#[test]
fn statusline_windows_map_to_five_hour_and_weekly() {
    let snapshot = parse_statusline_rate_limits(&record("", 7, 23.5).rate_limits, 7).unwrap();

    assert_eq!(snapshot.source, CLAUDE_STATUSLINE_SOURCE);
    assert_eq!(snapshot.observed_at, Some(7));
    assert_eq!(snapshot.windows.len(), 2);
    assert_eq!(snapshot.windows[0].slot, "primary");
    assert_eq!(snapshot.windows[0].window_minutes, Some(300));
    assert_eq!(snapshot.windows[0].used_percent, 23.5);
    assert_eq!(snapshot.windows[0].resets_at, Some(1_738_425_600_000));
    assert_eq!(snapshot.windows[1].window_minutes, Some(10_080));
    assert_eq!(snapshot.limit_reached_type, None);
}

#[test]
fn a_missing_window_is_dropped_and_a_full_one_is_flagged() {
    let snapshot =
        parse_statusline_rate_limits(&json!({ "seven_day": { "used_percentage": 100 } }), 1)
            .unwrap();

    assert_eq!(snapshot.windows.len(), 1);
    assert_eq!(snapshot.windows[0].resets_at, None);
    assert_eq!(snapshot.limit_reached_type.as_deref(), Some("secondary"));
    assert!(parse_statusline_rate_limits(&json!({}), 1).is_none());
}

#[test]
fn the_newest_record_of_the_same_account_wins() {
    let dir = tempdir().unwrap();
    write_record(dir.path(), "mine", &record("a", 100, 10.0)).unwrap();
    write_record(dir.path(), "same-account", &record("a", 200, 20.0)).unwrap();
    write_record(dir.path(), "other-account", &record("b", 300, 99.0)).unwrap();

    let snapshot = latest_for_session(dir.path(), "mine").unwrap();

    assert_eq!(snapshot.windows[0].used_percent, 20.0);
    assert_eq!(snapshot.observed_at, Some(200));
}

#[test]
fn a_session_without_its_own_record_shows_nothing() {
    let dir = tempdir().unwrap();
    write_record(dir.path(), "other", &record("", 100, 10.0)).unwrap();

    assert!(latest_for_session(dir.path(), "mine").is_none());
}
