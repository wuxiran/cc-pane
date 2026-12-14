//! MCP 参数结构体：会话 I/O（write / submit / status / wait / kill / output）、通知与 ccchan_say。
use cc_panes_core::services::terminal_service::SessionStatus;
use serde::Deserialize;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpWriteToSessionParams {
    /// 终端会话 ID（由 launch_task 返回）
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// 原样写入的文本。控制键用 JSON \u 转义：Esc "\u001b"、Ctrl+C "\u0003"、回车 "\r"
    pub text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpSubmitToSessionParams {
    /// 终端会话 ID（由 launch_task 返回）
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// 要提交的文本（可多行），工具自动补回车
    pub text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpGetSessionStatusParams {
    /// 终端会话 ID
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpWaitForSessionParams {
    /// 会话 ID（与 launchId 二选一）
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    /// launch ID（与 sessionId 二选一）
    #[serde(rename = "launchId")]
    pub launch_id: Option<String>,
    /// 目标状态列表：idle / waitingInput / error / exited / thinking / toolRunning / compacting / initializing
    #[serde(rename = "waitFor")]
    #[schemars(with = "Vec<String>")]
    pub wait_for: Vec<SessionStatus>,
    /// 超时毫秒，默认 180000，最大 570000
    #[serde(rename = "timeoutMs")]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpKillSessionParams {
    /// 要终止的终端会话 ID
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpGetSessionOutputParams {
    /// 终端会话 ID
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// 返回最近 N 行；不传默认 50，0 = 全部缓冲
    pub lines: Option<usize>,
}

pub fn notification_metadata_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["object", "null"]
    })
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpTriggerNotificationParams {
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub source: Option<String>,
    pub scope: Option<String>,
    #[serde(rename = "dedupeKey")]
    pub dedupe_key: Option<String>,
    #[serde(rename = "groupKey")]
    pub group_key: Option<String>,
    #[serde(rename = "onlyWhenUnfocused")]
    pub only_when_unfocused: Option<bool>,
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub metadata: Option<serde_json::Value>,
    /// 关联会话 ID；requiresInput 时必填，用户输入会写回该会话
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    /// 卡片带输入框，等用户回话
    #[serde(rename = "requiresInput")]
    pub requires_input: Option<bool>,
    /// 输入框占位文案
    #[serde(rename = "inputPlaceholder")]
    pub input_placeholder: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpCcChanSayParams {
    /// 要显示在 cc酱气泡中的文本。
    pub text: String,
    /// 显示时长，单位毫秒。默认约 5.4 秒，限制在 1200..=30000。
    pub duration_ms: Option<u64>,
}
