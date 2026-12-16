use super::*;
use crate::models::UsageEntry;

fn entry(date: &str, input: u64, model: Option<&str>) -> UsageEntry {
    UsageEntry {
        date: date.to_string(),
        token_input: input,
        token_output: 1,
        model: model.map(str::to_string),
        ..UsageEntry::default()
    }
}

fn scan() -> SessionUsageScan {
    SessionUsageScan {
        entries: vec![
            entry("2026-12-01", 10, Some("claude-opus-4-5")),
            entry("2026-12-01", 20, Some("claude-sonnet-4-5")),
            entry("2026-12-02", 5, Some("claude-opus-4-5")),
            entry("2026-12-02", 7, None),
        ],
        turn_dates: vec![
            "2026-12-01".into(),
            "2026-12-01".into(),
            "2026-12-03".into(),
        ],
        first_timestamp_ms: Some(1_000),
        last_timestamp_ms: Some(90_061_000),
        is_sidechain: false,
    }
}

#[test]
fn daily_aggregate_merges_tokens_and_turns_per_date() {
    let deltas = aggregate_scan("claude", "ws", &scan());
    let summary: Vec<_> = deltas
        .iter()
        .map(|d| (d.date.as_str(), d.token_input, d.token_output, d.turn_count))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("2026-12-01", 30, 2, 2),
            ("2026-12-02", 12, 2, 0),
            // 只有提问、没有用量的日子也要落库，否则热力图丢了这天
            ("2026-12-03", 0, 0, 1),
        ]
    );
    assert!(deltas
        .iter()
        .all(|d| d.cli_tool == "claude" && d.workspace_name == "ws"));
}

#[test]
fn sidechain_prompts_are_not_turns_and_not_sessions() {
    let mut scan = scan();
    scan.is_sidechain = true;
    let deltas = aggregate_scan("claude", "ws", &scan);
    assert!(deltas.iter().all(|d| d.turn_count == 0));
    // 子代理 token 仍计入总量
    assert_eq!(deltas.iter().map(|d| d.token_input).sum::<u64>(), 42);
    assert!(session_record("claude", "ws", &scan).is_none());
}

#[test]
fn model_aggregate_splits_by_model_and_falls_back_to_cli_name() {
    let models = aggregate_models("claude", "ws", &scan());
    let summary: Vec<_> = models
        .iter()
        .map(|m| (m.date.as_str(), m.model.as_str(), m.token_total()))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("2026-12-01", "claude-opus-4-5", 11),
            ("2026-12-01", "claude-sonnet-4-5", 21),
            ("2026-12-02", "claude", 8),
            ("2026-12-02", "claude-opus-4-5", 6),
        ]
    );
    let model_total: u64 = models.iter().map(UsageModelDelta::token_total).sum();
    let day_total: u64 = aggregate_scan("claude", "ws", &scan())
        .iter()
        .map(|d| d.token_input + d.token_output)
        .sum();
    assert_eq!(model_total, day_total);
}

#[test]
fn session_record_spans_first_to_last_timestamp() {
    let record = session_record("codex", "ws", &scan()).expect("session");
    assert_eq!(record.started_at_ms, 1_000);
    assert_eq!(record.ended_at_ms, 90_061_000);
    assert_eq!(record.turn_count, 3);
    assert_eq!(record.end_date, local_date_of_ms(90_061_000).unwrap());
}

#[test]
fn empty_or_untimed_files_are_not_sessions() {
    assert!(session_record("claude", "ws", &SessionUsageScan::default()).is_none());
    let mut untimed = scan();
    untimed.first_timestamp_ms = None;
    assert!(session_record("claude", "ws", &untimed).is_none());
}

#[test]
fn fill_activity_days_is_dense_and_keeps_values() {
    let start = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    let days = fill_activity_days(
        start,
        4,
        vec![
            UsageActivityDay {
                date: "2026-12-01".into(),
                tokens: 9,
                turns: 2,
            },
            // 区间外的行被丢弃
            UsageActivityDay {
                date: "2026-11-01".into(),
                tokens: 1,
                turns: 1,
            },
        ],
    );
    let summary: Vec<_> = days
        .iter()
        .map(|d| (d.date.as_str(), d.tokens, d.turns))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("2026-11-30", 0, 0),
            ("2026-12-01", 9, 2),
            ("2026-12-02", 0, 0),
            ("2026-12-03", 0, 0),
        ]
    );
}
