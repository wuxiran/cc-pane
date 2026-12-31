//! 回合因订阅额度用尽而失败的识别。结果放进 `turn_ended` 的 `usageLimit`：
//! `{"resetsAt": 毫秒 | null}`；没有这个字段就不是额度问题。
//!
//! 只认「等到重置就能继续」的订阅额度。瞬时 429、过载、登录失效、余额和消费上限都不算。
//! 重置时间只取自会话自己的进程，所以一定属于同一个账号；拿不准就给 null。
use super::*;
use std::collections::BTreeMap;

fn payload(resets_at_seconds: Option<i64>) -> Value {
    let resets_at = resets_at_seconds
        .filter(|seconds| *seconds > 0)
        .and_then(|seconds| seconds.checked_mul(1000));
    json!({ "resetsAt": resets_at })
}

/// 在 `turn_ended` 上附加识别结果；没有就保持原样。
pub(super) fn attach(mut turn_ended: Value, limit: Option<Value>) -> Value {
    if let Some(limit) = limit {
        turn_ended["usageLimit"] = limit;
    }
    turn_ended
}

/// claude-agent-acp 随 `usage_update` 带来的 `_claude/rateLimit`（SDK 的 rate_limit_info）。
#[derive(Default)]
pub(super) struct ClaudeRateLimit {
    info: Value,
    this_turn: bool,
}

impl ClaudeRateLimit {
    pub(super) fn begin_turn(&mut self) {
        self.this_turn = false;
    }

    pub(super) fn observe(&mut self, params: &Value) {
        if let Some(info) = params
            .pointer("/update/_meta/_claude~1rateLimit")
            .filter(|info| info.is_object())
        {
            self.info = info.clone();
            self.this_turn = true;
        }
    }

    /// `error` 是 `session/prompt` 被拒时的 JSON-RPC error 对象。
    pub(super) fn classify(&self, error: &Value) -> Option<Value> {
        let kind = error.pointer("/data/errorKind").and_then(Value::as_str);
        if kind.is_some_and(|kind| kind != "rate_limit") {
            return None;
        }
        // 新版适配器把本回合的额度信息直接放在错误里；旧版只有先前的 usage_update。
        let own = error
            .pointer("/data/rateLimit")
            .filter(|info| info.is_object());
        let info = own.unwrap_or(&self.info);
        if needs_payment(info) && (own.is_some() || self.this_turn) {
            return None;
        }
        let rejected = info["status"] == "rejected" && !needs_payment(info);
        let structured = kind.is_some() && rejected && (own.is_some() || self.this_turn);
        let message = error["message"].as_str().unwrap_or_default();
        if !structured && !is_limit_text(message) {
            return None;
        }
        Some(payload(info["resetsAt"].as_i64().filter(|_| rejected)))
    }
}

fn needs_payment(info: &Value) -> bool {
    info["errorCode"] == "credits_required" || info["rateLimitType"] == "overage"
}

/// 最后手段：旧版适配器不给结构化信息时，认 Claude Code 自己的固定句式
/// `You've hit your [session|weekly|Opus|…] limit`。同样句式的消费上限、
/// 组织月度上限要靠付费或管理员解决，排除在外。
fn is_limit_text(message: &str) -> bool {
    let message = message.strip_prefix("Internal error: ").unwrap_or(message);
    let Some(rest) = ["You've hit your ", "You've reached your "]
        .iter()
        .find_map(|prefix| message.strip_prefix(prefix))
    else {
        return false;
    };
    let mut words = rest.split(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | '·'));
    let name: Vec<&str> = words.by_ref().take(3).collect();
    let Some(end) = name.iter().position(|word| *word == "limit") else {
        return false;
    };
    !name[..end].iter().any(|word| {
        word.contains('\'') || ["monthly", "spend", "spending", "credit"].contains(word)
    })
}

/// 原生 Codex 的账号额度。`account/rateLimits/updated` 是稀疏更新，按 limitId 合并。
#[derive(Default)]
pub(super) struct CodexRateLimits {
    buckets: BTreeMap<String, Value>,
}

impl CodexRateLimits {
    pub(super) fn observe(&mut self, params: &Value) {
        self.merge(&params["rateLimits"]);
    }

    /// `account/rateLimits/read` 的结果，整体替换先前攒下的。
    pub(super) fn replace(&mut self, response: &Value) {
        let by_id = response["rateLimitsByLimitId"].as_object();
        self.buckets.clear();
        match by_id.filter(|buckets| !buckets.is_empty()) {
            Some(buckets) => {
                for (id, bucket) in buckets {
                    self.buckets.insert(id.clone(), bucket.clone());
                }
            }
            None => self.merge(&response["rateLimits"]),
        }
    }

    fn merge(&mut self, update: &Value) {
        let Some(update) = update.as_object() else {
            return;
        };
        let id = update
            .get("limitId")
            .and_then(Value::as_str)
            .unwrap_or("codex");
        let bucket = self
            .buckets
            .entry(id.to_string())
            .or_insert_with(|| json!({}));
        for (key, value) in update.iter().filter(|(_, value)| !value.is_null()) {
            bucket[key.as_str()] = value.clone();
        }
    }

    pub(super) fn classify(&self) -> Option<Value> {
        let out_of_credits = self.buckets.values().any(|bucket| {
            bucket["rateLimitReachedType"]
                .as_str()
                .is_some_and(|reached| reached.ends_with("credits_depleted"))
        });
        if out_of_credits {
            return None;
        }
        // 几个额度同时用尽时说不准拦下这一轮的是哪个，不猜。
        let mut exhausted = self.buckets.values().filter_map(bucket_reset);
        let reset = exhausted.next().filter(|_| exhausted.next().is_none());
        Some(payload(reset.flatten()))
    }
}

/// 一个额度里所有用尽的窗口都重置后才能继续。`None` = 没用尽，`Some(None)` = 用尽但时间不全。
fn bucket_reset(bucket: &Value) -> Option<Option<i64>> {
    ["primary", "secondary"]
        .iter()
        .map(|slot| &bucket[*slot])
        .filter(|window| {
            window["usedPercent"]
                .as_f64()
                .is_some_and(|used| used >= 100.0)
        })
        .map(|window| window["resetsAt"].as_i64())
        .reduce(|left, right| Some(left?.max(right?)))
}

/// `turn/completed` 的错误是不是订阅额度用尽。消费上限、`rateLimitExceeded`、过载都是别的值。
pub(super) fn is_codex_usage_limit(turn_completed: &Value) -> bool {
    turn_completed
        .pointer("/turn/error/codexErrorInfo")
        .and_then(Value::as_str)
        == Some("usageLimitExceeded")
}

#[cfg(test)]
#[path = "usage_limit_tests.rs"]
mod tests;
