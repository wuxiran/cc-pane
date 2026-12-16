//! Pi 与 Oh My Pi 的会话数据。OMP 是 Pi 的分支，格式相同，只有目录和来源标记不同。

mod transcript;

use super::{ContextObservation, ContextSource, IndexSource, SessionStore, Support, UsageSource};
use crate::models::{ParsedSessionTranscript, SessionUsageScan};
use crate::services::pi_session_service;
use std::path::{Path, PathBuf};

pub(super) struct PiStore {
    cli: &'static str,
    /// 主目录下的数据目录名。
    data_dir: &'static str,
    source_tag: &'static str,
}

pub(super) static PI: PiStore = PiStore {
    cli: "pi",
    data_dir: ".pi",
    source_tag: "pi-jsonl",
};
pub(super) static OMP: PiStore = PiStore {
    cli: "omp",
    data_dir: ".omp",
    source_tag: "omp-jsonl",
};

impl PiStore {
    fn sessions_dir(&self, home: &Path) -> PathBuf {
        home.join(self.data_dir).join("agent").join("sessions")
    }
}

impl SessionStore for PiStore {
    fn cli(&self) -> &'static str {
        self.cli
    }

    fn index(&self) -> Support<&dyn IndexSource> {
        Ok(self)
    }

    fn usage(&self) -> Support<&dyn UsageSource> {
        Ok(self)
    }

    fn context(&self) -> Support<&dyn ContextSource> {
        Ok(self)
    }
}

impl IndexSource for PiStore {
    fn local_root(&self, home: &Path) -> PathBuf {
        self.sessions_dir(home)
    }

    fn wsl_root(&self, distro: &str, user: &str) -> Option<PathBuf> {
        let data_dir = self.data_dir;
        Some(PathBuf::from(format!(
            r"\\wsl$\{distro}\home\{user}\{data_dir}\agent\sessions"
        )))
    }

    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String> {
        transcript::parse_pi_session_transcript(path)
    }

    fn binds_launch_by_file(&self) -> bool {
        true
    }
}

impl UsageSource for PiStore {
    fn label(&self) -> &'static str {
        self.cli
    }

    fn roots(&self, home: &Path, _use_env: bool) -> Vec<PathBuf> {
        vec![self.sessions_dir(home)]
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

impl ContextSource for PiStore {
    fn local_roots(
        &self,
        home: &Path,
        _provider_config_dir: &dyn Fn() -> Option<PathBuf>,
    ) -> Vec<PathBuf> {
        vec![self.sessions_dir(home)]
    }

    fn wsl_root(&self, wsl_home: &Path) -> PathBuf {
        self.sessions_dir(wsl_home)
    }

    fn is_session_file(&self, path: &Path, session_id: &str) -> bool {
        pi_session_service::read_session_metadata(path)
            .is_some_and(|metadata| metadata.session_id == session_id)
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

    fn source_tag(&self) -> &'static str {
        self.source_tag
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_and_omp_differ_only_in_directory_and_tag() {
        let home = Path::new("/home/u");
        for (store, dir, tag) in [(&PI, ".pi", "pi-jsonl"), (&OMP, ".omp", "omp-jsonl")] {
            let root = home.join(dir).join("agent").join("sessions");
            assert_eq!(store.local_root(home), root);
            assert_eq!(store.roots(home, true), vec![root.clone()]);
            assert_eq!(store.local_roots(home, &|| None), vec![root.clone()]);
            assert_eq!(ContextSource::wsl_root(store, home), root);
            assert_eq!(
                IndexSource::wsl_root(store, "Ubuntu", "tester"),
                Some(PathBuf::from(format!(
                    r"\\wsl$\Ubuntu\home\tester\{dir}\agent\sessions"
                )))
            );
            assert_eq!(store.label(), store.cli());
            assert_eq!(store.source_tag(), tag);
            assert!(store.binds_launch_by_file());
            assert_eq!(store.account_root(home), None);
        }
    }
}
