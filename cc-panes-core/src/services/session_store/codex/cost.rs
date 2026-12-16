//! Codex 的计费调用与订阅额度：都来自 rollout 里的 `token_count` 事件。

use super::super::{CostDecoder, CostSource};
use super::CodexStore;
use crate::models::RateLimitSnapshot;
use crate::services::codex_session_service::codex_model;
use crate::services::rate_limit_snapshot::codex_rate_limits_from_event;
use crate::services::session_cost::{CallTokens, RecordedCall, UNKNOWN_MODEL};
use serde_json::Value;
use std::path::Path;

impl CostSource for CodexStore {
    fn decoder(&self) -> Box<dyn CostDecoder> {
        Box::new(CodexCostDecoder::default())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CodexTotals {
    input: u64,
    cached: u64,
    write: u64,
    output: u64,
}

impl CodexTotals {
    fn from_usage(usage: &Value) -> Self {
        let field = |name: &str| usage.get(name).and_then(Value::as_u64).unwrap_or(0);
        Self {
            input: field("input_tokens"),
            cached: field("cached_input_tokens"),
            write: field("cache_write_input_tokens"),
            output: field("output_tokens"),
        }
    }

    fn minus(self, earlier: Self) -> Self {
        Self {
            input: self.input.saturating_sub(earlier.input),
            cached: self.cached.saturating_sub(earlier.cached),
            write: self.write.saturating_sub(earlier.write),
            output: self.output.saturating_sub(earlier.output),
        }
    }

    fn to_call(self) -> CallTokens {
        CallTokens {
            // Codex 的 input_tokens 已包含缓存读取与写入。
            input: self
                .input
                .saturating_sub(self.cached)
                .saturating_sub(self.write),
            write_short: self.write,
            read: self.cached,
            output: self.output,
            ..CallTokens::default()
        }
    }
}

#[derive(Debug, Default)]
struct CodexCostDecoder {
    /// 模型写在别的行里（`turn_context` 等），对之后的 token_count 生效。
    model: Option<String>,
    last_total: Option<CodexTotals>,
    events: u64,
    /// 日志里最后一次出现的订阅额度。
    rate_limits: Option<RateLimitSnapshot>,
}

impl CostDecoder for CodexCostDecoder {
    fn decode(&mut self, line: &str, _path: &Path, _offset: u64) -> Option<(String, RecordedCall)> {
        if !line.contains("\"token_count\"") && !line.contains("\"model\"") {
            return None;
        }
        let json = serde_json::from_str::<Value>(line).ok()?;
        if let Some(model) = codex_model(&json) {
            self.model = Some(model);
        }
        let is_token_count = json.get("type").and_then(Value::as_str) == Some("event_msg")
            && json.pointer("/payload/type").and_then(Value::as_str) == Some("token_count");
        if !is_token_count {
            return None;
        }
        // 只更新额度的 token_count（info 为 null 或累计值不变）也要先取额度再判重。
        if let Some(limits) = codex_rate_limits_from_event(&json) {
            self.rate_limits = Some(limits);
        }
        let total = json
            .pointer("/payload/info/total_token_usage")
            .map(CodexTotals::from_usage)?;
        // Codex 会重复发 token_count（比如只更新限额），累计值没变就不是新请求。
        if self.last_total == Some(total) {
            return None;
        }
        let call = json
            .pointer("/payload/info/last_token_usage")
            .map(CodexTotals::from_usage)
            .unwrap_or_else(|| total.minus(self.last_total.unwrap_or_default()));
        self.last_total = Some(total);
        self.events += 1;
        let model = self.model.as_deref().unwrap_or(UNKNOWN_MODEL).to_string();
        Some((
            format!("codex:{}", self.events),
            RecordedCall {
                model,
                tokens: call.to_call(),
            },
        ))
    }

    fn rate_limits(&self) -> Option<&RateLimitSnapshot> {
        self.rate_limits.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn decode(decoder: &mut CodexCostDecoder, line: Value) -> Option<(String, RecordedCall)> {
        decoder.decode(&format!("{line}\n"), Path::new("rollout.jsonl"), 0)
    }

    fn token_count(info: Value) -> Value {
        json!({"type": "event_msg", "payload": {"type": "token_count", "info": info}})
    }

    #[test]
    fn repeated_token_counts_are_not_new_requests() {
        let usage = json!({
            "input_tokens": 22_451,
            "cached_input_tokens": 13_056,
            "cache_write_input_tokens": 1_000,
            "output_tokens": 155,
        });
        let event = token_count(json!({"total_token_usage": usage, "last_token_usage": usage}));
        let mut decoder = CodexCostDecoder::default();
        let turn = json!({"type": "turn_context", "payload": {"model": "gpt-6.1-sol"}});
        assert!(decode(&mut decoder, turn).is_none());

        let (key, call) = decode(&mut decoder, event.clone()).expect("first request");
        assert_eq!(key, "codex:1");
        assert_eq!(call.model, "gpt-6.1-sol");
        let expected = CallTokens {
            input: 22_451 - 13_056 - 1_000,
            write_short: 1_000,
            read: 13_056,
            output: 155,
            ..CallTokens::default()
        };
        assert_eq!(call.tokens, expected);
        assert!(decode(&mut decoder, event).is_none());
    }

    #[test]
    fn without_last_usage_falls_back_to_the_total_delta() {
        let mut decoder = CodexCostDecoder::default();
        let calls = [100, 300].map(|total| {
            let info = json!({"total_token_usage": {"input_tokens": total}});
            decode(&mut decoder, token_count(info)).expect("new request")
        });
        assert_eq!(calls[0].1.tokens.input, 100);
        assert_eq!(calls[1].1.tokens.input, 200);
        assert_eq!(calls[1].0, "codex:2");
        assert_eq!(calls[0].1.model, UNKNOWN_MODEL);
    }

    #[test]
    fn rate_limits_follow_the_latest_token_count() {
        let mut decoder = CodexCostDecoder::default();
        assert!(decode(&mut decoder, token_count(Value::Null)).is_none());
        assert!(decoder.rate_limits().is_none());

        // 累计值不变的重复事件不是新请求，但额度仍要跟着更新。
        let info = json!({"total_token_usage": {"input_tokens": 100}});
        for (used, is_request) in [(10.0, true), (55.0, false)] {
            let mut event = token_count(info.clone());
            event["payload"]["rate_limits"] = json!({
                "primary": {"used_percent": used, "window_minutes": 300, "resets_at": 1_900_000_000}
            });
            assert_eq!(decode(&mut decoder, event).is_some(), is_request);
            let limits = decoder.rate_limits().expect("limits");
            assert_eq!(limits.windows[0].used_percent, used);
            assert_eq!(limits.windows[0].resets_at, Some(1_900_000_000_000));
        }
    }
}
