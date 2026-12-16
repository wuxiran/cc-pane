//! Grok Build：`<GROK_HOME>/sessions/<编码后的 cwd>/<会话 id>/chat_history.jsonl`，
//! 用量在同目录的 `updates.jsonl`；归档会话在 `archived_sessions`。
use super::roots::plain;
use super::*;
use crate::services::agent_transcript::{
    decode_grok_transcript_line, read_grok_transcript_messages, resolve_grok_transcript_file_in,
};
use crate::services::{external_usage_session_service, login_account};

pub(super) struct GrokSessions;

impl CliSessionStore for GrokSessions {
    fn id(&self) -> &'static str {
        "grok"
    }

    fn home_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.dir_roots(&home.join(".grok"))
    }

    fn dir_roots(&self, dir: &Path) -> Vec<PathBuf> {
        vec![dir.join("sessions"), dir.join("archived_sessions")]
    }

    /// 用量看 `~/.grok` 与登录账号（原口径，不看 `GROK_HOME`）；其余用途看 `GROK_HOME`。
    fn roots(&self, ctx: &RootContext, purpose: RootPurpose) -> Vec<SessionScanRoot> {
        let default_dir = ctx.home().map(|home| home.join(".grok"));
        let dir = match purpose {
            RootPurpose::Usage => default_dir,
            _ => ctx.env_dir("GROK_HOME").or(default_dir),
        };
        let mut roots = plain(dir.iter().flat_map(|dir| self.dir_roots(dir)));
        roots.extend(ctx.account_roots(self.id(), |dir| self.dir_roots(dir)));
        roots
    }

    fn transcript_reader(&self) -> Option<&dyn TranscriptReader> {
        Some(self)
    }
    fn usage_scanner(&self) -> Option<&dyn UsageScanner> {
        Some(self)
    }
    fn login_status(&self, probe: &LoginProbe) -> LoginAccountStatus {
        login_account::status::grok_status(probe.effective_dir)
    }
}

impl TranscriptReader for GrokSessions {
    fn locate(&self, ctx: &RootContext, session_id: &str, cwd: Option<&str>) -> Option<PathBuf> {
        session_roots(self, ctx, RootPurpose::Lookup)
            .iter()
            .find_map(|root| resolve_grok_transcript_file_in(&root.dir, session_id, cwd))
    }
    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String> {
        read_grok_transcript_messages(path)
    }
    fn invalid_id_message(&self) -> &'static str {
        "invalid Grok session id"
    }
    fn not_found_message(&self, _cli_tool: &str, session_id: &str) -> String {
        format!("no Grok chat_history.jsonl for session {session_id}")
    }
    fn decode_line(&self, raw: &str, line_no: usize) -> Vec<TranscriptMessage> {
        decode_grok_transcript_line(raw, &format!("L{line_no}"))
            .into_iter()
            .collect()
    }
}

impl UsageScanner for GrokSessions {
    /// 用量表一直用这个名字，和 CLI id 不同。
    fn label(&self) -> &'static str {
        "grokbuild"
    }
    fn files(&self, root: &Path) -> Vec<PathBuf> {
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
