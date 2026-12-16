//! Gemini 与 Grok。

use super::{SessionStore, Support, TranscriptSource, UsageSource};
use crate::models::{SessionUsageScan, TranscriptMessage};
use crate::services::{agent_transcript, external_usage_session_service};
use std::path::{Path, PathBuf};

/// Gemini：只有用量。
pub(super) struct GeminiStore;

impl SessionStore for GeminiStore {
    fn cli(&self) -> &'static str {
        "gemini"
    }

    fn usage(&self) -> Support<&dyn UsageSource> {
        Ok(self)
    }
}

impl UsageSource for GeminiStore {
    fn label(&self) -> &'static str {
        "gemini"
    }

    fn roots(&self, home: &Path, _use_env: bool) -> Vec<PathBuf> {
        vec![home.join(".gemini")]
    }

    /// 账号目录替换的是用户主目录，数据在它下面的 `.gemini` 里。
    fn account_roots(&self, account_dir: &Path) -> Vec<PathBuf> {
        vec![account_dir.join(".gemini")]
    }

    fn collect_files(&self, root: &Path) -> Vec<PathBuf> {
        external_usage_session_service::collect_gemini_session_files(root)
    }

    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        external_usage_session_service::read_gemini_session_usage(path).map(|entries| {
            SessionUsageScan {
                entries,
                ..SessionUsageScan::default()
            }
        })
    }
}

/// Grok：用量与对话记录。
pub(super) struct GrokStore;

impl SessionStore for GrokStore {
    fn cli(&self) -> &'static str {
        "grok"
    }

    fn usage(&self) -> Support<&dyn UsageSource> {
        Ok(self)
    }

    fn transcript(&self) -> Support<&dyn TranscriptSource> {
        Ok(self)
    }
}

impl UsageSource for GrokStore {
    /// 与 CLI id 不同：统计行一直以这个名字入库。
    fn label(&self) -> &'static str {
        "grokbuild"
    }

    fn roots(&self, home: &Path, _use_env: bool) -> Vec<PathBuf> {
        self.account_roots(&home.join(".grok"))
    }

    fn account_roots(&self, account_dir: &Path) -> Vec<PathBuf> {
        vec![
            account_dir.join("sessions"),
            account_dir.join("archived_sessions"),
        ]
    }

    fn collect_files(&self, root: &Path) -> Vec<PathBuf> {
        external_usage_session_service::collect_grok_usage_files(root)
    }

    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        external_usage_session_service::read_grok_session_usage(path).map(|entries| {
            SessionUsageScan {
                entries,
                ..SessionUsageScan::default()
            }
        })
    }
}

/// 不声明 `line_decoder`：「最后一条回复」目前不读 Grok，声明了会改变对外结果。
impl TranscriptSource for GrokStore {
    fn find_file(&self, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
        agent_transcript::resolve_grok_transcript_file(session_id, cwd)
    }

    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String> {
        agent_transcript::read_grok_transcript_messages(path)
    }

    fn invalid_id_message(&self) -> &'static str {
        "invalid Grok session id"
    }

    fn not_found_message(&self, session_id: &str) -> String {
        format!("no Grok chat_history.jsonl for session {session_id}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_usage_reads_the_dot_gemini_directory() {
        assert_eq!(GeminiStore.label(), "gemini");
        let expected = vec![Path::new("/base").join(".gemini")];
        assert_eq!(GeminiStore.roots(Path::new("/base"), true), expected);
        assert_eq!(GeminiStore.account_roots(Path::new("/base")), expected);
    }

    #[test]
    fn grok_usage_keeps_its_stored_label_and_both_directories() {
        assert_eq!(GrokStore.label(), "grokbuild");
        let dirs = |base: PathBuf| vec![base.join("sessions"), base.join("archived_sessions")];
        assert_eq!(
            GrokStore.roots(Path::new("/home/u"), true),
            dirs(PathBuf::from("/home/u/.grok"))
        );
        assert_eq!(
            GrokStore.account_roots(Path::new("/acct")),
            dirs(PathBuf::from("/acct"))
        );
    }

    #[test]
    fn grok_is_not_used_for_last_reply() {
        assert!(GrokStore.line_decoder().is_none());
    }
}
