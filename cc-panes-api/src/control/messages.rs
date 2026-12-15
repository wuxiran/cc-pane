//! 上行（桌面 → daemon）与下行（daemon → 桌面）消息。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{codes, message_type};

/// 桌面 → daemon。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ControlUplink {
    UiProviderHello(UiProviderHello),
    UiAccept(UiAccept),
    UiResult(UiResult),
    UiBusy(UiBusy),
    LaunchAck(LaunchAck),
}

impl ControlUplink {
    /// 本协议的全部上行 `type`。测试据此核对每个变体都有金样。
    pub const TYPES: &'static [&'static str] = &[
        "uiProviderHello",
        "uiAccept",
        "uiResult",
        "uiBusy",
        "launchAck",
    ];

    /// `Ok(None)`：不是本协议的消息（交给旧解析器）；`Err`：是本协议的类型但字段坏了，
    /// 或者根本不是带 `type` 的 JSON。
    pub fn parse(text: &str) -> serde_json::Result<Option<Self>> {
        let kind = message_type(text)?;
        if !Self::TYPES.contains(&kind.as_str()) {
            return Ok(None);
        }
        serde_json::from_str(text).map(Some)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("control uplink serializes")
    }
}

/// daemon → 桌面。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ControlDownlink {
    UiProviderWelcome(UiProviderWelcome),
    UiCall(UiCall),
    UiGo(UiGo),
    UiCancel(UiCancel),
    OrchestratorEvent(OrchestratorEvent),
}

impl ControlDownlink {
    pub const TYPES: &'static [&'static str] = &[
        "uiProviderWelcome",
        "uiCall",
        "uiGo",
        "uiCancel",
        "orchestratorEvent",
    ];

    /// 语义同 [`ControlUplink::parse`]。
    pub fn parse(text: &str) -> serde_json::Result<Option<Self>> {
        let kind = message_type(text)?;
        if !Self::TYPES.contains(&kind.as_str()) {
            return Ok(None);
        }
        serde_json::from_str(text).map(Some)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("control downlink serializes")
    }
}

/// 桌面注册成 UI 提供者（docs/123 §4.1）。每次连上都发，与 hidden 列表同一时机。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiProviderHello {
    pub protocol: u32,
    pub instance_id: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub orchestrator_protocol: u32,
    #[serde(default)]
    pub app_version: String,
    /// 桥子路由的私有 loopback 监听（§4.6）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_endpoint: Option<BridgeEndpoint>,
}

impl UiProviderHello {
    pub fn has_capability(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|c| c == capability)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeEndpoint {
    pub url: String,
    pub token: String,
}

/// Private hop only. The daemon derives this role from the public Bearer token
/// and the desktop checks the independent loopback credential first.
pub const BRIDGE_ROLE_HEADER: &str = "x-ccpanes-bridge-role";

/// 谁是编排宿主。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostRole {
    Daemon,
    Desktop,
    /// 没有宿主（docs/123 §7 #4 / #7）。
    #[serde(rename = "none")]
    Vacant,
    /// 新版对端发来的、本版本不认识的值。
    #[serde(other)]
    Unknown,
}

/// daemon 对 hello 的应答（§4.1）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiProviderWelcome {
    /// daemon 的 control 协议版本。
    pub protocol: u32,
    /// 是否接受这条连接当 UI 提供者（缺 `ui_provider_v1` 或协议号为 0 时拒绝）。
    pub accepted: bool,
    /// 这条连接是否是当前 primary（§4.3：最近一次 hello 的那个）。
    pub primary: bool,
    pub host: HostRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_epoch: Option<u64>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 拒绝原因，给日志看。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 工具面（`/mcp` = core，`/mcp/full` = full）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolSurface {
    Core,
    Full,
    #[serde(other)]
    Unknown,
}

/// daemon 请桌面执行一个 (b) 类 UI 工具（§4.2）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiCall {
    pub call_id: String,
    pub tool: String,
    pub surface: ToolSurface,
    /// MCP 参数原样转发。
    #[serde(default)]
    pub args: Value,
    /// 取自 MCP URL 的 `launchId`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_launch_id: Option<String>,
    /// 取自 MCP URL 的 `acpChatId=bot-<id>`（调用方是 Bot 时）。只在协商了
    /// `ui_tool_forward_v1` 时有意义；缺省即「调用方不是 Bot」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_bot_id: Option<String>,
    /// 写出时的剩余预算。握手模式（`ui_call_handshake_v1`）下它是**接单窗口**：
    /// 桌面收到后只回 `uiAccept`，不执行；daemon 只在窗口内回 `uiGo`。
    /// 执行预算在 `uiGo.deadlineMs` 里。
    pub deadline_ms: u64,
}

/// 桌面收到 `uiCall` 后、执行任何东西之前的确认（握手第一步，docs/123 §4.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiAccept {
    pub call_id: String,
}

/// daemon 对 `uiAccept` 的放行：调用仍在途、未过期，daemon 已把它标成「执行中」。
/// 桌面**只有**收到它才开始执行，执行期限是 `deadlineMs`（到期回
/// `UI_CALL_EXECUTION_TIMEOUT`）。daemon 已判超时 / 已撤销的调用拿到的是 `uiCancel`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiGo {
    pub call_id: String,
    pub deadline_ms: u64,
}

/// 桌面执行结果。`ok = true` 时 `text` 是工具原始返回字符串，否则看 `error`。
///
/// `isError = true`（只在协商了 `ui_tool_forward_v1` 时出现）：工具执行了、按 MCP 语义回了
/// `isError`，`text` 是工具原始正文，调用方应原样回 `isError` 结果（[`Self::into_reply`]）。
/// 这时 `ok = false` 且 `error` 是 `UI_TOOL_FAILED`（正文同 `text`）：不认识 `isError` 的
/// 对端照旧当成「工具报错」，不会把它当成功。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiResult {
    pub call_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<UiError>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
}

/// [`UiResult`] 按 MCP 结果的三种形状折开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiReply {
    /// 工具正常返回：原样作为 MCP 文本结果。
    Text(String),
    /// 工具执行了、回了 `isError`：原样作为 `isError` 的文本结果。
    ToolError(String),
    /// 转发 / 执行层面的失败：调用方用 [`UiError::tool_error_text`] 出 `isError` 正文。
    Failed(UiError),
}

impl UiResult {
    pub fn ok(call_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            ok: true,
            text: Some(text.into()),
            error: None,
            is_error: false,
        }
    }

    pub fn err(call_id: impl Into<String>, error: UiError) -> Self {
        Self {
            call_id: call_id.into(),
            ok: false,
            text: None,
            error: Some(error),
            is_error: false,
        }
    }

    /// 工具执行了、回了 MCP `isError`（`ui_tool_forward_v1`）：`text` 是工具原始正文。
    pub fn tool_error(call_id: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            call_id: call_id.into(),
            ok: false,
            error: Some(UiError::new(codes::UI_TOOL_FAILED, text.clone())),
            text: Some(text),
            is_error: true,
        }
    }

    /// 折成 MCP 结果的三种形状。`isError` 优先于 `ok`；`ok = false` 却没带错误体时给
    /// `UI_TOOL_FAILED`（同 [`Self::into_outcome`]）。
    pub fn into_reply(self) -> UiReply {
        if self.is_error {
            return UiReply::ToolError(self.text.unwrap_or_default());
        }
        match self.into_outcome() {
            Ok(text) => UiReply::Text(text),
            Err(error) => UiReply::Failed(error),
        }
    }

    /// 折成「工具文本或错误」。`ok = false` 却没带错误体时给 `UI_TOOL_FAILED`。
    pub fn into_outcome(self) -> Result<String, UiError> {
        if self.ok {
            Ok(self.text.unwrap_or_default())
        } else {
            Err(self.error.unwrap_or_else(|| {
                UiError::new(
                    codes::UI_TOOL_FAILED,
                    "desktop reported failure without detail",
                )
            }))
        }
    }
}

/// 转发失败的结构化错误。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
}

impl UiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        let retryable = matches!(
            code.as_str(),
            codes::DESKTOP_NOT_RUNNING | codes::DESKTOP_NOT_READY | codes::DESKTOP_BUSY
        );
        Self {
            code,
            message: message.into(),
            retryable,
        }
    }

    /// 工具**确定没有执行**：没有桌面 / 桌面未就绪 / 队列满 / 接单窗口内没放行
    /// （`UI_CALL_TIMEOUT`，握手保证桌面之后也不会执行）。其余错误（断线、执行超时、
    /// 工具自身报错）一律视为「可能已执行」，调用方不能据此重放非幂等操作。
    pub fn never_executed(&self) -> bool {
        matches!(
            self.code.as_str(),
            codes::DESKTOP_NOT_RUNNING
                | codes::DESKTOP_NOT_READY
                | codes::DESKTOP_BUSY
                | codes::UI_CALL_TIMEOUT
                | codes::UI_TOOL_NOT_FORWARDABLE
                | codes::UI_TOOL_INVALID_PARAMS
        )
    }

    /// 返回给 MCP 调用方的 `isError` 文本（§4.2：JSON `{"code","retryable","tool",...}`）。
    /// `mayHaveExecuted` 把 [`Self::never_executed`] 的分类带给调用方。
    pub fn tool_error_text(&self, tool: &str) -> String {
        serde_json::json!({
            "code": self.code,
            "retryable": self.retryable,
            "mayHaveExecuted": !self.never_executed(),
            "tool": tool,
            "message": self.message,
        })
        .to_string()
    }
}

/// 取消原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiCancelReason {
    Timeout,
    ClientCancelled,
    HostChanged,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiCancel {
    pub call_id: String,
    pub reason: UiCancelReason,
}

/// 桌面拒绝执行（前端未就绪等）。daemon 立刻按 `DESKTOP_NOT_READY` 返回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiBusy {
    pub call_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 宿主侧的编排事件（§4.4）。桌面按原事件名、原 payload 调 `app.emit`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorEvent {
    pub event: String,
    #[serde(default)]
    pub payload: Value,
}

/// primary 桌面确认某个启动已经成为标签（§6.3）。daemon 据此把它移出 launch outbox。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchAck {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
}
