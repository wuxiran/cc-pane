//! 用量归属：终端会话、会话文件属于哪个 CLI 与工作空间。

use super::UsageStatsService;
use crate::services::cli_sessions::UsageScanner;
use std::path::Path;
use tracing::warn;

const GLOBAL_WORKSPACE: &str = "_global";
const UNKNOWN_CLI: &str = "unknown";

impl UsageStatsService {
    pub(super) fn resolve_pty_context(&self, session_id: &str) -> (String, String) {
        match self.launch_history.find_by_pty_session_id(session_id) {
            Ok(Some(record)) => (
                normalize_cli(&record.cli_tool, UNKNOWN_CLI),
                normalize_workspace(record.workspace_name.as_deref()),
            ),
            Ok(None) => (UNKNOWN_CLI.to_string(), GLOBAL_WORKSPACE.to_string()),
            Err(error) => {
                warn!(session_id = %session_id, err = %error, "Failed to resolve usage pty context");
                (UNKNOWN_CLI.to_string(), GLOBAL_WORKSPACE.to_string())
            }
        }
    }

    pub(super) fn resolve_session_workspace(
        &self,
        scanner: &dyn UsageScanner,
        path: &Path,
    ) -> String {
        let session_id = match scanner.session_id(path) {
            Some(session_id) => session_id,
            None => return GLOBAL_WORKSPACE.to_string(),
        };
        match self.launch_history.find_by_resume_session_id(&session_id) {
            Ok(Some(record)) => normalize_workspace(record.workspace_name.as_deref()),
            Ok(None) => GLOBAL_WORKSPACE.to_string(),
            Err(error) => {
                warn!(session_id = %session_id, err = %error, "Failed to resolve usage session workspace");
                GLOBAL_WORKSPACE.to_string()
            }
        }
    }
}

fn normalize_cli(cli_tool: &str, fallback: &str) -> String {
    let value = cli_tool.trim();
    if value.is_empty() || value == "none" {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

fn normalize_workspace(workspace_name: Option<&str>) -> String {
    workspace_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(GLOBAL_WORKSPACE)
        .to_string()
}
