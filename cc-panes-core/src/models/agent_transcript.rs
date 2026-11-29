use serde::{Deserialize, Serialize};

/// 扁平化的 agent 对话消息（只读 Chat 视图用，不做 Orca 全 block AST）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptMessage {
    pub id: String,
    pub role: TranscriptRole,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TranscriptRole {
    User,
    Assistant,
    Reasoning,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadAgentTranscriptParams {
    pub cli_tool: String,
    pub resume_session_id: String,
    #[serde(default)]
    pub cwd: Option<String>,
    /// 返回最近 N 条消息（user/assistant/reasoning/tool 均计入）。默认 200。
    #[serde(default)]
    pub limit: Option<u32>,
    /// 从末尾再往前跳过的消息数（「加载更早」）。默认 0。
    #[serde(default)]
    pub offset_from_end: Option<u32>,
    /// Stable exclusive boundary for older pages; takes precedence over offset.
    #[serde(default)]
    pub before_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadAgentTranscriptResult {
    pub messages: Vec<TranscriptMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    /// 解码得到的消息总数（分页前）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_estimate: Option<u64>,
    /// Compatibility: this window omits messages on either side.
    pub truncated: bool,
    /// Whether messages exist before this page (not merely after it).
    #[serde(default)]
    pub has_earlier: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<AgentTranscriptErrorCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentTranscriptErrorCode {
    NotFound,
    UnsupportedCli,
    ParseError,
    IoError,
    InvalidSessionId,
    CursorExpired,
}

impl ReadAgentTranscriptResult {
    pub fn ok(
        messages: Vec<TranscriptMessage>,
        file_path: String,
        total_estimate: u64,
        truncated: bool,
    ) -> Self {
        let next_before_message_id = if truncated {
            messages.first().map(|message| message.id.clone())
        } else {
            None
        };
        Self {
            messages,
            file_path: Some(file_path),
            total_estimate: Some(total_estimate),
            truncated,
            has_earlier: truncated,
            next_before_message_id,
            error_code: None,
            error_message: None,
        }
    }

    pub fn err(code: AgentTranscriptErrorCode, message: impl Into<String>) -> Self {
        Self {
            messages: Vec::new(),
            file_path: None,
            total_estimate: None,
            truncated: false,
            has_earlier: false,
            next_before_message_id: None,
            error_code: Some(code),
            error_message: Some(message.into()),
        }
    }
}

pub const DEFAULT_TRANSCRIPT_LIMIT: u32 = 200;
pub const MAX_TRANSCRIPT_LIMIT: u32 = 2_000;

/// 终端会话的只读对话记录（`GET /api/sessions/{id}/conversation`，移动端对话视图）。
/// 所有可选字段都可缺失：旧服务端 / 未捕获 resume id / shell 会话都要能解码。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConversation {
    pub session_id: String,
    /// 该会话的 CLI 是否有可读的对话记录（claude/codex/grok）。false = 用终端视图。
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_session_id: Option<String>,
    /// 会话状态（`SessionStatus` 的 camelCase 字符串，如 `waitingInput`）。会话已不在时缺失。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// 记录文件指纹（长度:mtime）。客户端带 `since` 回来，未变化时 `unchanged=true` 且不解析文件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub unchanged: bool,
    #[serde(default)]
    pub messages: Vec<TranscriptMessage>,
    #[serde(default)]
    pub has_earlier: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before_message_id: Option<String>,
    /// `after` 模式下超出 limit 还有更多新消息，客户端应以最后一条为 after 继续拉。
    #[serde(default)]
    pub has_later: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<AgentTranscriptErrorCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// 会话处于 waitingInput 时，从终端末尾解析出的提示与选项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_prompt: Option<PendingPrompt>,
}

/// 等待确认的提示：`options` 为空时客户端给通用按钮（允许/拒绝/Esc）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPrompt {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub options: Vec<PromptOption>,
}

/// 一个可点选项：`key` 是要写进终端的按键（数字选项即数字本身）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptOption {
    pub key: String,
    pub label: String,
}
