//! Gemini CLI：`<主目录或 GEMINI_CLI_HOME>/.gemini/tmp/**/session-*.json`。只有用量和登录状态。
use super::*;
use crate::services::{external_usage_session_service, login_account};

pub(super) struct GeminiSessions;

impl CliSessionStore for GeminiSessions {
    fn id(&self) -> &'static str {
        "gemini"
    }
    /// `GEMINI_CLI_HOME` 替换的是主目录本身，所以两种目录规则相同。
    fn home_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.dir_roots(home)
    }
    fn dir_roots(&self, dir: &Path) -> Vec<PathBuf> {
        vec![dir.join(".gemini")]
    }
    fn usage_scanner(&self) -> Option<&dyn UsageScanner> {
        Some(self)
    }
    fn login_status(&self, probe: &LoginProbe) -> LoginAccountStatus {
        login_account::status::gemini_status(&probe.layout.data_dir(probe.effective_dir))
    }
}

impl UsageScanner for GeminiSessions {
    fn label(&self) -> &'static str {
        "gemini"
    }
    fn files(&self, root: &Path) -> Vec<PathBuf> {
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
