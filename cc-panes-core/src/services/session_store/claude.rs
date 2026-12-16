//! Claude 的会话数据：`<config>/projects/<项目>/<会话 id>.jsonl`。

use super::SessionStore;

/// Claude Code。
pub(super) struct ClaudeStore;

impl SessionStore for ClaudeStore {
    fn cli(&self) -> &'static str {
        "claude"
    }
}

use std::path::{Path, PathBuf};

pub(crate) fn claude_project_roots(
    _home: &Path,
    _env_config_dir: Option<PathBuf>,
    _provider_config_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    Vec::new()
}
