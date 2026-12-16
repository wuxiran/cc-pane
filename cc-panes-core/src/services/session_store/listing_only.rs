//! 只支持列出历史会话的 CLI：Cursor、Freehand。

use super::SessionStore;

/// Cursor Agent。
pub(super) struct CursorStore;

impl SessionStore for CursorStore {
    fn cli(&self) -> &'static str {
        "cursor"
    }
}

/// Freehand。
pub(super) struct FreehandStore;

impl SessionStore for FreehandStore {
    fn cli(&self) -> &'static str {
        "freehand"
    }
}
