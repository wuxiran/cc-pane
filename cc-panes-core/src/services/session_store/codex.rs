//! Codex 的会话数据：`<CODEX_HOME>/sessions/YYYY/MM/DD/rollout-*.jsonl`。

use super::SessionStore;

/// Codex。
pub(super) struct CodexStore;

impl SessionStore for CodexStore {
    fn cli(&self) -> &'static str {
        "codex"
    }
}
