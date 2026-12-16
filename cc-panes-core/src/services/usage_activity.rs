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
#[path = "usage_activity_tests.rs"]
mod tests;
