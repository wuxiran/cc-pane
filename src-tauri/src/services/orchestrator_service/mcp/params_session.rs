//! MCP 参数结构体：会话 I/O（write / submit / status / wait / kill / output）、通知与 ccchan_say。
use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpWriteToSessionParams {
    /// 终端会话 ID（由 launch_task 返回）
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
    /// 原样写入的文本。控制键用 JSON \u 转义：Esc "\u001b"、Ctrl+C "\u0003"、回车 "\r"
    pub(super) text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpSubmitToSessionParams {
    /// 终端会话 ID（由 launch_task 返回）
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
    /// 要提交的文本（可多行），工具自动补回车
    pub(super) text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpGetSessionStatusParams {
    /// 终端会话 ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpWaitForSessionParams {
    /// 会话 ID（与 launchId 二选一）
    #[serde(rename = "sessionId")]
    pub(super) session_id: Option<String>,
    /// launch ID（与 sessionId 二选一）
    #[serde(rename = "launchId")]
    pub(super) launch_id: Option<String>,
    /// 目标状态列表：idle / waitingInput / error / exited / thinking / toolRunning / compacting / initializing
    #[serde(rename = "waitFor")]
    #[schemars(with = "Vec<String>")]
    pub(super) wait_for: Vec<SessionStatus>,
    /// 超时毫秒，默认 180000，最大 570000
    #[serde(rename = "timeoutMs")]
    pub(super) timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpKillSessionParams {
    /// 要终止的终端会话 ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpGetSessionOutputParams {
    /// 终端会话 ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
    /// 返回最近 N 行；不传默认 50，0 = 全部缓冲
    pub(super) lines: Option<usize>,
}

pub(super) fn notification_metadata_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["object", "null"]
    })
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpTriggerNotificationParams {
    pub(super) kind: String,
    pub(super) title: String,
    pub(super) body: Option<String>,
    pub(super) source: Option<String>,
    pub(super) scope: Option<String>,
    #[serde(rename = "dedupeKey")]
    pub(super) dedupe_key: Option<String>,
    #[serde(rename = "groupKey")]
    pub(super) group_key: Option<String>,
    #[serde(rename = "onlyWhenUnfocused")]
    pub(super) only_when_unfocused: Option<bool>,
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub(super) metadata: Option<serde_json::Value>,
    /// 关联会话 ID；requiresInput 时必填，用户输入会写回该会话
    #[serde(rename = "sessionId")]
    pub(super) session_id: Option<String>,
    /// 卡片带输入框，等用户回话
    #[serde(rename = "requiresInput")]
    pub(super) requires_input: Option<bool>,
    /// 输入框占位文案
    #[serde(rename = "inputPlaceholder")]
    pub(super) input_placeholder: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpCcChanSayParams {
    /// 要显示在 cc酱气泡中的文本。
    pub(super) text: String,
    /// 显示时长，单位毫秒。默认约 5.4 秒，限制在 1200..=30000。
    pub(super) duration_ms: Option<u64>,
}

impl From<McpTriggerNotificationParams> for NotificationRequest {
    fn from(value: McpTriggerNotificationParams) -> Self {
        Self {
            kind: value.kind,
            title: value.title,
            body: value.body,
            source: value.source,
            scope: value.scope,
            dedupe_key: value.dedupe_key,
            group_key: value.group_key,
            only_when_unfocused: value.only_when_unfocused,
            metadata: value.metadata,
            session_id: value.session_id,
            requires_input: value.requires_input,
            input_placeholder: value.input_placeholder,
        }
    }
}
