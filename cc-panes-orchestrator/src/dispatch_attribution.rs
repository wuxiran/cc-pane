//! 派发归属里与宿主无关的部分（docs/123 S6 自 src-tauri `dispatch_attribution.rs` 搬入）。
use cc_panes_core::models::TaskDispatchEnvelope;

/// 重派（重试）时从旧信封带过来的归属；这类派发没有调用方身份。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InheritedAttribution {
    pub parent_chat_id: Option<String>,
    pub parent_title: Option<String>,
}

impl InheritedAttribution {
    pub fn from_envelope(envelope: &TaskDispatchEnvelope) -> Option<Self> {
        let inherited = Self {
            parent_chat_id: envelope.parent_chat_id.clone(),
            parent_title: envelope.parent_title.clone(),
        };
        (inherited != Self::default()).then_some(inherited)
    }
}
