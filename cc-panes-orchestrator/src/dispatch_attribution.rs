//! 派发归属里与宿主无关的部分（docs/123 S6 自 src-tauri `dispatch_attribution.rs` 搬入）。
use cc_panes_core::models::TaskDispatchEnvelope;

pub use cc_panes_core::services::acp_chat_service::bridge::BOT_CHAT_PREFIX;
/// Automation 运行时的 chat id 前缀（`auto-<automationId>-<ms>`）；派发归属据此认出来源。
pub use cc_panes_core::services::automation_service::AUTOMATION_CHAT_PREFIX;

/// 重派（重试）时从旧信封带过来的归属；这类派发没有调用方身份。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InheritedAttribution {
    pub parent_chat_id: Option<String>,
    pub parent_title: Option<String>,
    /// 旧信封里没有父绑定时的父会话：只作归属（显示派发方），重派时不当作显式
    /// `parentSessionId`，不会为它登记 leader（docs/121 2.8b）。
    pub parent_session_id: Option<String>,
}

impl InheritedAttribution {
    pub fn from_envelope(envelope: &TaskDispatchEnvelope) -> Option<Self> {
        let inherited = Self {
            parent_chat_id: envelope.parent_chat_id.clone(),
            parent_title: envelope.parent_title.clone(),
            parent_session_id: envelope
                .parent_binding_id
                .is_none()
                .then(|| envelope.parent_session_id.clone())
                .flatten(),
        };
        (inherited != Self::default()).then_some(inherited)
    }
}
