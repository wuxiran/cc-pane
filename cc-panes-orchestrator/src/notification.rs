//! 通知端口（`OrchestratorNotifier`）的 DTO：触发请求与结果（docs/123 S6）。
//!
//! 从 src-tauri `notification_service.rs` 原样搬来，serde 形状不变；src-tauri 经
//! `crate::services::{NotificationRequest, NotificationTriggerResult}` 重导出，调用点不变。
//! `sent()` / `skipped()` 原为模块私有，跨 crate 后改为 `pub`。
use crate::mcp::params_session::McpTriggerNotificationParams;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationRequest {
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub dedupe_key: Option<String>,
    #[serde(default)]
    pub group_key: Option<String>,
    #[serde(default)]
    pub only_when_unfocused: Option<bool>,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub requires_input: Option<bool>,
    #[serde(default)]
    pub input_placeholder: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationTriggerResult {
    pub sent: bool,
    pub skipped: bool,
    pub reason: Option<String>,
}

impl NotificationTriggerResult {
    pub fn sent() -> Self {
        Self {
            sent: true,
            skipped: false,
            reason: None,
        }
    }

    pub fn skipped(reason: impl Into<String>) -> Self {
        Self {
            sent: false,
            skipped: true,
            reason: Some(reason.into()),
        }
    }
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

/// Private control events for participating desktops. Neither event goes to the WebView.
pub const HOOK_OBSERVED: &str = "session-hook-observed";
pub const HOST_NOTICE: &str = "host-notification";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookObservation {
    pub session_id: String,
    pub event: String,
    pub task_binding_id: Option<String>,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostNotice {
    Request(NotificationRequest),
    TurnEnd {
        session: String,
        seq: u64,
        summary: Option<String>,
        group: Option<String>,
    },
    Waiting {
        session: String,
        group: Option<String>,
    },
    Error {
        session: String,
        error: Option<String>,
        group: Option<String>,
    },
    Exited {
        session: String,
        exit: i32,
        group: Option<String>,
    },
    Slow {
        session: String,
        tool: String,
        id: Option<String>,
        seconds: u64,
        group: Option<String>,
    },
    Digest {
        count: u64,
        latest: String,
    },
}
