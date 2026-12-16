use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub char_count: u64,
    pub token_input: u64,
    pub token_output: u64,
    pub token_cache_read: u64,
    pub token_cache_creation: u64,
}

impl UsageTotals {
    pub fn add_delta(&mut self, delta: &UsageStatsDelta) {
        self.char_count += delta.char_count;
        self.token_input += delta.token_input;
        self.token_output += delta.token_output;
        self.token_cache_read += delta.token_cache_read;
        self.token_cache_creation += delta.token_cache_creation;
    }

    pub fn token_total(&self) -> u64 {
        self.token_input + self.token_output + self.token_cache_read + self.token_cache_creation
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageDayPoint {
    pub date: String,
    pub by_cli: HashMap<String, UsageTotals>,
    pub claude_chars: u64,
    pub codex_chars: u64,
    pub unknown_chars: u64,
    pub claude_tokens_in: u64,
    pub claude_tokens_out: u64,
    pub claude_cache_read: u64,
    pub claude_cache_creation: u64,
    pub codex_tokens_in: u64,
    pub codex_tokens_out: u64,
    pub codex_cache_read: u64,
    pub codex_cache_creation: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageQueryResult {
    pub series: Vec<UsageDayPoint>,
    pub totals: UsageTotals,
    pub by_cli: HashMap<String, UsageTotals>,
    pub workspaces: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UsageStatsDelta {
    pub date: String,
    pub cli_tool: String,
    pub workspace_name: String,
    pub char_count: u64,
    pub token_input: u64,
    pub token_output: u64,
    pub token_cache_read: u64,
    pub token_cache_creation: u64,
    /// 当日用户提问数（「轮消息」）：真人输入的 prompt，不含工具结果 / 元消息 / 子代理。
    pub turn_count: u64,
}

impl UsageStatsDelta {
    pub fn is_empty(&self) -> bool {
        self.char_count == 0
            && self.turn_count == 0
            && self.token_input == 0
            && self.token_output == 0
            && self.token_cache_read == 0
            && self.token_cache_creation == 0
    }
}

#[derive(Debug, Clone)]
pub struct UsageStatsRow {
    pub date: String,
    pub cli_tool: String,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, Default)]
pub struct UsageEntry {
    pub date: String,
    pub token_input: u64,
    pub token_output: u64,
    pub token_cache_read: u64,
    pub token_cache_creation: u64,
    /// 产出这条用量的模型（transcript 里有就带上；没有时聚合按 CLI 名归类）。
    pub model: Option<String>,
}

impl UsageEntry {
    pub fn token_total(&self) -> u64 {
        self.token_input + self.token_output + self.token_cache_read + self.token_cache_creation
    }

    pub fn is_empty(&self) -> bool {
        self.token_input == 0
            && self.token_output == 0
            && self.token_cache_read == 0
            && self.token_cache_creation == 0
    }
}

/// 一份会话文件完整扫描的结果：逐条用量 + 活跃度信息。
#[derive(Debug, Clone, Default)]
pub struct SessionUsageScan {
    pub entries: Vec<UsageEntry>,
    /// 每个用户提问一条，值为该提问的本地日期（YYYY-MM-DD）。
    pub turn_dates: Vec<String>,
    /// 会话内最早 / 最晚一条带时间戳记录的 epoch 毫秒。
    pub first_timestamp_ms: Option<i64>,
    pub last_timestamp_ms: Option<i64>,
    /// 子代理（sidechain）转录：不算独立会话，也不算用户提问。
    pub is_sidechain: bool,
}

impl SessionUsageScan {
    pub fn observe_timestamp(&mut self, timestamp_ms: i64) {
        self.first_timestamp_ms = Some(
            self.first_timestamp_ms
                .map_or(timestamp_ms, |current| current.min(timestamp_ms)),
        );
        self.last_timestamp_ms = Some(
            self.last_timestamp_ms
                .map_or(timestamp_ms, |current| current.max(timestamp_ms)),
        );
    }
}

/// 单日按模型聚合的 token（写库用）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageModelDelta {
    pub date: String,
    pub cli_tool: String,
    pub workspace_name: String,
    pub model: String,
    pub token_input: u64,
    pub token_output: u64,
    pub token_cache_read: u64,
    pub token_cache_creation: u64,
}

impl UsageModelDelta {
    pub fn token_total(&self) -> u64 {
        self.token_input + self.token_output + self.token_cache_read + self.token_cache_creation
    }
}

/// 单个会话文件的时间跨度（写库用）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageSessionRecord {
    pub cli_tool: String,
    pub workspace_name: String,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    /// 结束时间的本地日期，用于按区间筛选。
    pub end_date: String,
    pub turn_count: u64,
}

/// 首页活跃度面板的一天。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageActivityDay {
    pub date: String,
    pub tokens: u64,
    pub turns: u64,
}

/// 单日单模型 token 合计。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageModelDayPoint {
    pub date: String,
    pub model: String,
    pub tokens: u64,
}

/// 区间内最长的一次会话。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageLongestSession {
    pub cli_tool: String,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub duration_ms: i64,
}

/// `query_usage_activity` 的返回：热力图 + 模型趋势 + 会话统计。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageActivityResult {
    /// 连续日期（含今天），无数据的日子 tokens/turns 为 0。
    pub days: Vec<UsageActivityDay>,
    /// 最近 `model_days` 天按模型的 token（稀疏，仅非零项）。
    pub models: Vec<UsageModelDayPoint>,
    pub session_count: u64,
    pub longest_session: Option<UsageLongestSession>,
    pub workspaces: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UsageScanState {
    pub jsonl_path: String,
    pub last_byte_offset: u64,
    pub last_mtime_ms: i64,
    pub scanned_at: String,
}
