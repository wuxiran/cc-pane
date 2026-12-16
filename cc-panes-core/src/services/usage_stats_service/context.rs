//! 当前会话的上下文用量：认出会话、读会话文件、缓存观测值。

use super::file_meta::{file_identity, modified_mtime_ms};
use super::session_files::find_context_session_file;
use super::UsageStatsService;
use crate::models::ContextUsageSnapshot;
use crate::services::cli_sessions::{store, ContextObservation, ContextReader};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

pub(super) struct ContextRequest {
    pub(super) record: crate::repository::LaunchRecord,
    pub(super) pty_session_id: String,
    pub(super) cli: String,
    pub(super) context: &'static dyn ContextReader,
    pub(super) resume_id: String,
}

#[derive(Debug, Clone)]
pub(super) struct ContextFileCache {
    pub(super) path: PathBuf,
    pub(super) resume_id: String,
    pub(super) file_identity: (u64, u64),
    pub(super) file_len: u64,
    pub(super) modified_at_ms: i64,
    pub(super) byte_offset: u64,
    pub(super) observation: Option<ContextObservation>,
}

impl UsageStatsService {
    /// Resolve and parse the latest context observation for one managed PTY session.
    /// This intentionally does not use the historical usage aggregate.
    pub fn context_usage_for_pty(&self, pty_session_id: &str) -> ContextUsageSnapshot {
        let acquired = self
            .context_reads
            .lock()
            .map(|mut reads| reads.insert(pty_session_id.to_string()))
            .unwrap_or(false);
        if !acquired {
            return ContextUsageSnapshot::error("SOURCE_UNAVAILABLE", now_millis());
        }
        let result = self.context_usage_for_pty_uncached(pty_session_id);
        if let Ok(mut reads) = self.context_reads.lock() {
            reads.remove(pty_session_id);
        }
        result
    }

    fn context_usage_for_pty_uncached(&self, pty_session_id: &str) -> ContextUsageSnapshot {
        let observed_at = now_millis();
        let request = match self.context_request(pty_session_id, observed_at) {
            Ok(request) => request,
            Err(snapshot) => {
                self.invalidate_context_usage(pty_session_id);
                return *snapshot;
            }
        };
        if let Ok(mut cache) = self.context_file_cache.lock() {
            if cache
                .get(pty_session_id)
                .is_some_and(|entry| entry.resume_id != request.resume_id)
            {
                cache.remove(pty_session_id);
            }
        }
        let path = self
            .cached_context_path(&request.pty_session_id, &request.resume_id)
            .filter(|path| path.is_file())
            .or_else(|| find_context_session_file(self, &request));
        let Some(path) = path else {
            self.invalidate_context_usage(pty_session_id);
            // resume id 由创建方预分配，CLI 在首轮对话前不会写 transcript：
            // 文件还没出现是「新会话尚未开始」，不是错误。
            return ContextUsageSnapshot::waiting("WAITING_FIRST_RESPONSE", observed_at);
        };
        let snapshot = self.read_context_snapshot(&request, &path, observed_at);
        // The identity can change while a slow UNC/transcript read is in progress.
        match self.context_request(pty_session_id, observed_at) {
            Ok(current) if current.resume_id == request.resume_id => snapshot,
            _ => {
                self.invalidate_context_usage(pty_session_id);
                ContextUsageSnapshot::waiting("SESSION_IDENTITY_CHANGED", observed_at)
            }
        }
    }

    /// Forget observations on clear/resume. The identity owner must also clear or
    /// update launch_history so a later poll cannot rediscover the old transcript.
    pub fn invalidate_context_usage(&self, pty_session_id: &str) {
        if let Ok(mut cache) = self.context_file_cache.lock() {
            cache.remove(pty_session_id);
        }
        if let Ok(mut costs) = self.session_costs.lock() {
            costs.remove(pty_session_id);
        }
    }

    pub(super) fn context_request(
        &self,
        pty_session_id: &str,
        observed_at: i64,
    ) -> Result<ContextRequest, Box<ContextUsageSnapshot>> {
        if !valid_context_session_id(pty_session_id) {
            return Err(Box::new(ContextUsageSnapshot::error(
                "SESSION_NOT_FOUND",
                observed_at,
            )));
        }
        let record = match self.launch_history.find_by_pty_session_id(pty_session_id) {
            Ok(Some(record)) => record,
            Ok(None) => {
                return Err(Box::new(ContextUsageSnapshot::error(
                    "SESSION_NOT_FOUND",
                    observed_at,
                )))
            }
            Err(error) => {
                warn!(pty_session_id = %pty_session_id, err = %error, "Failed to resolve context launch history");
                return Err(Box::new(ContextUsageSnapshot::error(
                    "SOURCE_UNAVAILABLE",
                    observed_at,
                )));
            }
        };
        let cli = record.cli_tool.trim().to_ascii_lowercase();
        let Some(context) = store(&cli)
            .and_then(|store| store.context_reader())
            .filter(|_| !record.runtime_kind.eq_ignore_ascii_case("ssh"))
        else {
            return Err(Box::new(ContextUsageSnapshot::error(
                "RUNTIME_UNSUPPORTED",
                observed_at,
            )));
        };
        let Some(resume_id) = record
            .resume_session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != "new")
            .map(str::to_owned)
        else {
            return Err(Box::new(ContextUsageSnapshot::waiting(
                "WAITING_FIRST_RESPONSE",
                observed_at,
            )));
        };
        if !valid_context_session_id(&resume_id) {
            return Err(Box::new(ContextUsageSnapshot::error(
                "SESSION_NOT_FOUND",
                observed_at,
            )));
        }
        if record.runtime_kind.eq_ignore_ascii_case("wsl") && !self.wsl_scan_allowed() {
            return Err(Box::new(ContextUsageSnapshot::error(
                "SOURCE_UNAVAILABLE",
                observed_at,
            )));
        }
        Ok(ContextRequest {
            record,
            pty_session_id: pty_session_id.to_string(),
            cli,
            context,
            resume_id,
        })
    }

    fn cached_context_path(&self, pty_session_id: &str, resume_id: &str) -> Option<PathBuf> {
        self.context_file_cache.lock().ok().and_then(|cache| {
            cache
                .get(pty_session_id)
                .and_then(|entry| (entry.resume_id == resume_id).then(|| entry.path.clone()))
        })
    }

    pub(super) fn read_context_snapshot(
        &self,
        request: &ContextRequest,
        path: &Path,
        observed_at: i64,
    ) -> ContextUsageSnapshot {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                warn!(path = %path.display(), err = %error, "Failed to read context usage metadata");
                return ContextUsageSnapshot::error("SOURCE_UNAVAILABLE", observed_at);
            }
        };
        let file_len = metadata.len();
        let modified_at_ms = modified_mtime_ms(&metadata);
        let file_identity = file_identity(&metadata);
        let cached = self
            .context_file_cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(&request.pty_session_id).cloned());
        if let Some(entry) = cached.as_ref().filter(|entry| {
            entry.path == path
                && entry.resume_id == request.resume_id
                && entry.file_identity == file_identity
                && entry.file_len == file_len
                && entry.modified_at_ms == modified_at_ms
        }) {
            return self.context_observation_snapshot(
                request,
                entry.observation.as_ref(),
                observed_at,
            );
        }
        let reusable = cached.as_ref().filter(|entry| {
            entry.path == path
                && entry.resume_id == request.resume_id
                && entry.file_identity == file_identity
                && entry.file_len < file_len
                && modified_at_ms >= entry.modified_at_ms
        });
        let from_offset = reusable.map(|entry| entry.byte_offset).unwrap_or(0);
        let (new_observation, byte_offset) = match request.context.read_latest(path, from_offset) {
            Ok(value) => value,
            Err(error) => {
                warn!(path = %path.display(), err = %error, "Failed to read context usage");
                return ContextUsageSnapshot::error("SOURCE_UNAVAILABLE", observed_at);
            }
        };
        // Only an appended tail of the same transcript may omit a usage line.
        // A new resume/path, replaced or truncated file must start with unknown usage.
        let observation =
            new_observation.or_else(|| reusable.and_then(|entry| entry.observation.clone()));
        if let Ok(mut cache) = self.context_file_cache.lock() {
            cache.insert(
                request.pty_session_id.clone(),
                ContextFileCache {
                    path: path.to_path_buf(),
                    resume_id: request.resume_id.clone(),
                    file_identity,
                    file_len,
                    modified_at_ms,
                    byte_offset,
                    observation: observation.clone(),
                },
            );
        }
        self.context_observation_snapshot(request, observation.as_ref(), observed_at)
    }
}

pub(super) fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis().max(0)
}

pub(super) fn valid_context_session_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':'))
}
