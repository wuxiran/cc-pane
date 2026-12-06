//! 首页活跃度面板的纯聚合逻辑：把一份会话文件的扫描结果拆成
//! 日聚合（token + 用户提问数）、日 × 模型 token、会话时间跨度，
//! 以及把稀疏的日聚合补齐成连续日期序列。
//!
//! 「轮消息」= 用户提问数：真人输入的 prompt（Claude `type: user` 文本消息，
//! Codex `event_msg/user_message`），不含工具结果、元消息与子代理。
//! 会话时长 = 会话文件里最早与最晚一条带时间戳记录的间隔（resume 续聊会拉长它）。

use crate::models::{
    SessionUsageScan, UsageActivityDay, UsageModelDelta, UsageSessionRecord, UsageStatsDelta,
};
use chrono::{Duration as ChronoDuration, Local, NaiveDate, TimeZone};
use std::collections::{BTreeMap, HashMap};

/// 日聚合：token 四项与提问数按日期合并。
pub fn aggregate_scan(
    cli_tool: &str,
    workspace_name: &str,
    scan: &SessionUsageScan,
) -> Vec<UsageStatsDelta> {
    let mut by_date = BTreeMap::<String, UsageStatsDelta>::new();
    fn day<'a>(
        by_date: &'a mut BTreeMap<String, UsageStatsDelta>,
        cli_tool: &str,
        workspace_name: &str,
        date: &str,
    ) -> &'a mut UsageStatsDelta {
        by_date
            .entry(date.to_string())
            .or_insert_with(|| UsageStatsDelta {
                date: date.to_string(),
                cli_tool: cli_tool.to_string(),
                workspace_name: workspace_name.to_string(),
                ..UsageStatsDelta::default()
            })
    }
    for entry in &scan.entries {
        let delta = day(&mut by_date, cli_tool, workspace_name, &entry.date);
        delta.token_input += entry.token_input;
        delta.token_output += entry.token_output;
        delta.token_cache_read += entry.token_cache_read;
        delta.token_cache_creation += entry.token_cache_creation;
    }
    if !scan.is_sidechain {
        for date in &scan.turn_dates {
            day(&mut by_date, cli_tool, workspace_name, date).turn_count += 1;
        }
    }
    by_date.into_values().collect()
}

/// 日 × 模型 token。无模型信息的条目按 CLI 名归类，保证总量与日聚合一致。
pub fn aggregate_models(
    cli_tool: &str,
    workspace_name: &str,
    scan: &SessionUsageScan,
) -> Vec<UsageModelDelta> {
    let mut by_key = BTreeMap::<(String, String), UsageModelDelta>::new();
    for entry in &scan.entries {
        let model = entry
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or(cli_tool)
            .to_string();
        let delta = by_key
            .entry((entry.date.clone(), model.clone()))
            .or_insert_with(|| UsageModelDelta {
                date: entry.date.clone(),
                cli_tool: cli_tool.to_string(),
                workspace_name: workspace_name.to_string(),
                model,
                ..UsageModelDelta::default()
            });
        delta.token_input += entry.token_input;
        delta.token_output += entry.token_output;
        delta.token_cache_read += entry.token_cache_read;
        delta.token_cache_creation += entry.token_cache_creation;
    }
    by_key
        .into_values()
        .filter(|delta| delta.token_total() > 0)
        .collect()
}

/// 会话跨度。子代理转录、没有时间戳或没有任何活动的文件不算会话。
pub fn session_record(
    cli_tool: &str,
    workspace_name: &str,
    scan: &SessionUsageScan,
) -> Option<UsageSessionRecord> {
    if scan.is_sidechain || (scan.entries.is_empty() && scan.turn_dates.is_empty()) {
        return None;
    }
    let started_at_ms = scan.first_timestamp_ms?;
    let ended_at_ms = scan.last_timestamp_ms?.max(started_at_ms);
    Some(UsageSessionRecord {
        cli_tool: cli_tool.to_string(),
        workspace_name: workspace_name.to_string(),
        started_at_ms,
        ended_at_ms,
        end_date: local_date_of_ms(ended_at_ms)?,
        turn_count: scan.turn_dates.len() as u64,
    })
}

/// 把稀疏日聚合补齐为 `[start, start + days)` 的连续序列。
pub fn fill_activity_days(
    start: NaiveDate,
    days: u32,
    rows: Vec<UsageActivityDay>,
) -> Vec<UsageActivityDay> {
    let mut by_date: HashMap<String, UsageActivityDay> = rows
        .into_iter()
        .map(|row| (row.date.clone(), row))
        .collect();
    (0..days)
        .map(|offset| {
            let date = (start + ChronoDuration::days(i64::from(offset)))
                .format("%Y-%m-%d")
                .to_string();
            by_date.remove(&date).unwrap_or(UsageActivityDay {
                date,
                tokens: 0,
                turns: 0,
            })
        })
        .collect()
}

fn local_date_of_ms(ms: i64) -> Option<String> {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.date_naive().format("%Y-%m-%d").to_string())
}

#[cfg(test)]
mod tests {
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
}
