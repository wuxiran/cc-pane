//! Gemini 与 Grok。

use super::SessionStore;

/// Gemini：只有用量。
pub(super) struct GeminiStore;

impl SessionStore for GeminiStore {
    fn cli(&self) -> &'static str {
        "gemini"
    }
}

/// Grok：用量与对话记录。
pub(super) struct GrokStore;

impl SessionStore for GrokStore {
    fn cli(&self) -> &'static str {
        "grok"
    }
}
