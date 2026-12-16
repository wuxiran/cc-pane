//! Pi 与 Oh My Pi（omp，Pi 的分支）：会话格式相同，只有目录和标识不同。
//! `~/<.pi|.omp>/agent/sessions/**/*.jsonl`。
use super::*;
use crate::services::{pi_session_service, session_index_parser};

pub(super) struct PiSessions {
    id: &'static str,
    home_dir: &'static str,
    context_source: &'static str,
}

pub(super) static PI: PiSessions = PiSessions {
    id: "pi",
    home_dir: ".pi",
    context_source: "pi-jsonl",
};
pub(super) static OMP: PiSessions = PiSessions {
    id: "omp",
    home_dir: ".omp",
    context_source: "omp-jsonl",
};

impl CliSessionStore for PiSessions {
    fn id(&self) -> &'static str {
        self.id
    }
    fn home_roots(&self, home: &Path) -> Vec<PathBuf> {
        vec![home.join(self.home_dir).join("agent").join("sessions")]
    }
    fn index_reader(&self) -> Option<&dyn IndexReader> {
        Some(self)
    }
    fn context_reader(&self) -> Option<&dyn ContextReader> {
        Some(self)
    }
    fn usage_scanner(&self) -> Option<&dyn UsageScanner> {
        Some(self)
    }
}

impl IndexReader for PiSessions {
    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String> {
        session_index_parser::parse_pi_session_transcript(path)
    }
    fn binds_launch_from_file(&self) -> bool {
        true
    }
}

impl ContextReader for PiSessions {
    fn policy(&self) -> ContextPolicy {
        ContextPolicy {
            source: self.context_source,
            reserved_tokens: 0,
            default_window: None,
        }
    }

    fn read_latest(
        &self,
        path: &Path,
        from_offset: u64,
    ) -> Result<(Option<ContextObservation>, u64), String> {
        let (latest, offset) = pi_session_service::read_latest_context_usage(path, from_offset)?;
        let observation = latest.map(|value| ContextObservation {
            used_tokens: value
                .usage
                .token_input
                .saturating_add(value.usage.token_cache_read)
                .saturating_add(value.usage.token_cache_creation),
            window_tokens: None,
            window_diagnostic: None,
            model: value.model,
        });
        Ok((observation, offset))
    }

    fn is_session_file(&self, path: &Path, session_id: &str) -> bool {
        self.session_id(path).as_deref() == Some(session_id)
    }
}

impl UsageScanner for PiSessions {
    fn label(&self) -> &'static str {
        self.id
    }
    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        pi_session_service::read_session_usage(path, 0).map(|(entries, _)| SessionUsageScan {
            entries,
            ..SessionUsageScan::default()
        })
    }
    fn session_id(&self, path: &Path) -> Option<String> {
        pi_session_service::read_session_metadata(path).map(|metadata| metadata.session_id)
    }
}
