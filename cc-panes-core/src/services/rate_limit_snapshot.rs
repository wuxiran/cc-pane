//! 订阅额度（usage limit）快照解析。
//!
//! 只解析 CLI 自己写进本地会话日志的数字，不访问网络、不读凭据：
//! - Codex：rollout JSONL 里 `event_msg` / `token_count` 事件的 `payload.rate_limits`
//!   （Codex 后端随每次响应下发，`primary` / `secondary` 两个窗口）。新版给
//!   `resets_at`（epoch 秒），旧版给 `resets_in_seconds`（相对事件时间）。
//! - Claude Code：transcript 不记录额度，这里没有对应解析——宁可不显示也不编数字。

use crate::models::{RateLimitSnapshot, RateLimitWindow};
use serde_json::Value;

pub(crate) const CODEX_SESSION_LOG_SOURCE: &str = "codex-session-log";
const WINDOW_SLOTS: [&str; 2] = ["primary", "secondary"];

/// 从一行 Codex rollout 事件里取额度。不是 token_count 或没有可用窗口时返回 None。
pub(crate) fn codex_rate_limits_from_event(event: &Value) -> Option<RateLimitSnapshot> {
    if event.get("type").and_then(Value::as_str) != Some("event_msg")
        || event.pointer("/payload/type").and_then(Value::as_str) != Some("token_count")
    {
        return None;
    }
    let observed_at = event
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
        .map(|time| time.timestamp_millis());
    parse_codex_rate_limits(event.pointer("/payload/rate_limits")?, observed_at)
}

/// `rate_limits` 对象 → 快照。`observed_at` 是事件时间（毫秒），用来换算旧版相对重置时间。
pub(crate) fn parse_codex_rate_limits(
    value: &Value,
    observed_at: Option<i64>,
) -> Option<RateLimitSnapshot> {
    let object = value.as_object()?;
    let windows: Vec<RateLimitWindow> = WINDOW_SLOTS
        .iter()
        .filter_map(|slot| parse_window(slot, object.get(*slot)?, observed_at))
        .collect();
    if windows.is_empty() {
        return None;
    }
    let text = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    Some(RateLimitSnapshot {
        source: CODEX_SESSION_LOG_SOURCE.to_string(),
        windows,
        plan_type: text("plan_type"),
        limit_reached_type: text("rate_limit_reached_type"),
        observed_at,
    })
}

fn parse_window(slot: &str, value: &Value, observed_at: Option<i64>) -> Option<RateLimitWindow> {
    let used_percent = value.get("used_percent")?.as_f64()?;
    if !used_percent.is_finite() || used_percent < 0.0 {
        return None;
    }
    let window_minutes = value
        .get("window_minutes")
        .and_then(Value::as_u64)
        .filter(|minutes| *minutes > 0);
    let resets_at = match value.get("resets_at").and_then(Value::as_i64) {
        Some(seconds) if seconds > 0 => seconds.checked_mul(1000),
        _ => value
            .get("resets_in_seconds")
            .and_then(Value::as_i64)
            .zip(observed_at)
            .and_then(|(seconds, at)| at.checked_add(seconds.checked_mul(1000)?)),
    };
    Some(RateLimitWindow {
        slot: slot.to_string(),
        used_percent: used_percent.min(100.0),
        window_minutes,
        resets_at,
    })
}

#[cfg(test)]
#[path = "rate_limit_snapshot_tests.rs"]
mod tests;
