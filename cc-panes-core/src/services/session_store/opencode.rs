//! OpenCode：会话在 SQLite 里，有用量和列表。

use super::SessionStore;

/// OpenCode。
pub(super) struct OpenCodeStore;

impl SessionStore for OpenCodeStore {
    fn cli(&self) -> &'static str {
        "opencode"
    }
}
