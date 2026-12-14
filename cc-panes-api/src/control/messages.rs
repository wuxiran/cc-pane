//! 上行（桌面 → daemon）与下行（daemon → 桌面）消息。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{codes, message_type};

/// 桌面 → daemon。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ControlUplink {
    UiProviderHello(UiProviderHello),
    UiResult(UiResult),
    UiBusy(UiBusy),
    LaunchAck(LaunchAck),
}

impl ControlUplink {
    /// 本协议的全部上行 `type`。测试据此核对每个变体都有金样。
    pub const TYPES: &'static [&'static str] =
        &["uiProviderHello", "uiResult", "uiBusy", "launchAck"];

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
    UiCancel(UiCancel),
    OrchestratorEvent(OrchestratorEvent),
}

impl ControlDownlink {
    pub const TYPES: &'static [&'static str] = &[
        "uiProviderWelcome",
        "uiCall",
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
    /// 桥子路由的私有 loopback 监听（§4.6，S11 才用）。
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
    /// 桌面侧的执行期限。到期桌面自行放弃并回 `UI_CALL_TIMEOUT`。
    pub deadline_ms: u64,
}

/// 桌面执行结果。`ok = true` 时 `text` 是工具原始返回字符串，否则看 `error`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiResult {
    pub call_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<UiError>,
}

impl UiResult {
    pub fn ok(call_id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            call_id: call_id.into(),
            ok: true,
            text: Some(text.into()),
            error: None,
        }
    }

    pub fn err(call_id: impl Into<String>, error: UiError) -> Self {
        Self {
            call_id: call_id.into(),
            ok: false,
            text: None,
            error: Some(error),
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

    /// 返回给 MCP 调用方的 `isError` 文本（§4.2：JSON `{"code","retryable","tool",...}`）。
    pub fn tool_error_text(&self, tool: &str) -> String {
        serde_json::json!({
            "code": self.code,
            "retryable": self.retryable,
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
