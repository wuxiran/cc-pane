//! 读 Claude statusLine 交接文件里的订阅额度（issue #62，写方见
//! `cc_cli_adapters::claude_rate_limits`）。
//!
//! 额度按账号算，所以先看这个会话属于哪个账号，再在同账号的会话里取最新的一份：
//! 别的会话刚发过请求，这个会话也该看到新数字。

use crate::models::{RateLimitSnapshot, RateLimitWindow};
use cc_cli_adapters::claude_rate_limits::{read_record, record_dir, record_path};
use serde_json::Value;
use std::path::Path;
use std::time::{Duration, SystemTime};

pub(crate) const CLAUDE_STATUSLINE_SOURCE: &str = "claude-statusline";

/// 7 天窗口过后，记录里的数字全部作废，文件可以删了。
const STALE_RECORD_AGE: Duration = Duration::from_secs(8 * 24 * 3600);

/// statusLine 的窗口名 → (前端用的 slot, 窗口长度分钟)。
const WINDOWS: [(&str, &str, u64); 2] = [
    ("five_hour", "primary", 300),
    ("seven_day", "secondary", 10_080),
];

/// 这个 PTY 会话所在账号的最新额度；会话还没收到过 statusLine 数据时返回 None。
pub(crate) fn latest_for_session(
    data_dir: &Path,
    pty_session_id: &str,
) -> Option<RateLimitSnapshot> {
    let own = read_record(&record_path(data_dir, pty_session_id)?)?;
    let mut newest = own.clone();
    if let Ok(entries) = std::fs::read_dir(record_dir(data_dir)) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_stale(&entry) {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if let Some(record) = read_record(&path) {
                if record.account == own.account && record.observed_at > newest.observed_at {
                    newest = record;
                }
            }
        }
    }
    parse_statusline_rate_limits(&newest.rate_limits, newest.observed_at)
}

fn is_stale(entry: &std::fs::DirEntry) -> bool {
    entry
        .metadata()
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > STALE_RECORD_AGE)
}

/// statusLine 的 `rate_limits` → 快照：`used_percentage` 0-100，`resets_at` 是 epoch 秒。
pub(crate) fn parse_statusline_rate_limits(
    value: &Value,
    observed_at: i64,
) -> Option<RateLimitSnapshot> {
    let windows: Vec<RateLimitWindow> = WINDOWS
        .iter()
        .filter_map(|(key, slot, minutes)| {
            let window = value.get(*key)?;
            let used = window.get("used_percentage")?.as_f64()?;
            if !used.is_finite() || used < 0.0 {
                return None;
            }
            Some(RateLimitWindow {
                slot: (*slot).to_string(),
                used_percent: used.min(100.0),
                window_minutes: Some(*minutes),
                resets_at: window
                    .get("resets_at")
                    .and_then(Value::as_i64)
                    .filter(|seconds| *seconds > 0)
                    .and_then(|seconds| seconds.checked_mul(1000)),
            })
        })
        .collect();
    if windows.is_empty() {
        return None;
    }
    let limit_reached_type = windows
        .iter()
        .find(|window| window.used_percent >= 100.0)
        .map(|window| window.slot.clone());
    Some(RateLimitSnapshot {
        source: CLAUDE_STATUSLINE_SOURCE.to_string(),
        windows,
        plan_type: None,
        limit_reached_type,
        observed_at: Some(observed_at),
    })
}

#[cfg(test)]
#[path = "claude_rate_limits_tests.rs"]
mod tests;
