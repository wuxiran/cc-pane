//! Codex 的会话数据：`<CODEX_HOME>/sessions/YYYY/MM/DD/rollout-*.jsonl`。

mod cost;
mod index;

use super::{
    jsonl, ContextObservation, ContextSource, CostSource, IndexSource, LineDecoder, ListQuery,
    ListSource, SessionStore, StoredSession, Support, TranscriptSource, UsageSource, WslListing,
};
use crate::models::{SessionUsageScan, TranscriptMessage};
use crate::services::agent_transcript::claude_codex;
use crate::services::codex_session_service::{self, CodexSession};
use std::fs;
use std::path::{Path, PathBuf};

/// Codex 自己算上下文百分比时，先从已用和窗口里各扣掉这部分固定开销。
const CONTEXT_BASELINE_TOKENS: u64 = 12_000;

/// Codex。
pub(super) struct CodexStore;

impl SessionStore for CodexStore {
    fn cli(&self) -> &'static str {
        "codex"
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
    fn cost(&self) -> Support<&dyn CostSource> {
        Ok(self)
    }
    fn transcript(&self) -> Support<&dyn TranscriptSource> {
        Ok(self)
    }
    fn list(&self) -> Support<&dyn ListSource> {
        Ok(self)
    }
}

impl UsageSource for CodexStore {
    fn label(&self) -> &'static str {
        "codex"
    }

    /// 用量统计历来只扫 `~/.codex`，不看 `CODEX_HOME`。
    fn roots(&self, home: &Path, _use_env: bool) -> Vec<PathBuf> {
        vec![home.join(".codex").join("sessions")]
    }

    /// 扫描旧隔离目录（legacy）的会话作为用量统计来源。
    ///
    /// 历史上 CC-Panes 把 Codex 关进 `~/.cache/cc-panes/codex-home/<sessionId>`，其 sessions
    /// 子目录就是 `<sessionId>/sessions`（**不是** `<sessionId>/.codex/sessions`——原代码路径
    /// 拼错导致一直扫不到）。现已去隔离、不再新建此目录，但旧目录里仍有历史 jsonl，保留扫描
    /// 以免丢失既往用量统计。真实 `~/.codex/sessions` 已在 `roots` 中单独纳入。
    fn legacy_roots(&self, home: &Path) -> Vec<PathBuf> {
        let codex_home_root = home.join(".cache").join("cc-panes").join("codex-home");
        let Ok(entries) = fs::read_dir(codex_home_root) else {
            return Vec::new();
        };
        entries
            .flatten()
            .map(|entry| entry.path().join("sessions"))
            .filter(|path| path.is_dir())
            .collect()
    }

    fn account_roots(&self, account_dir: &Path) -> Vec<PathBuf> {
        vec![account_dir.join("sessions")]
    }

    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        codex_session_service::scan_session_usage(path)
    }

    fn session_id(&self, path: &Path) -> Option<String> {
        codex_session_service::read_session_meta(path)
            .map(|(session_id, _)| session_id)
            .or_else(|| jsonl::file_stem(path))
    }
}

/// 当前 `CODEX_HOME`（或 `~/.codex`）的会话目录。空的 `CODEX_HOME` 在这里不当作未设置，
/// 与索引的规则不同。
fn current_sessions_root(home: &Path) -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
        .join("sessions")
}

impl ContextSource for CodexStore {
    fn local_roots(
        &self,
        home: &Path,
        _provider_config_dir: &dyn Fn() -> Option<PathBuf>,
    ) -> Vec<PathBuf> {
        vec![current_sessions_root(home)]
    }

    fn wsl_root(&self, wsl_home: &Path) -> PathBuf {
        wsl_home.join(".codex").join("sessions")
    }

    fn is_session_file(&self, path: &Path, session_id: &str) -> bool {
        path.file_stem().and_then(|value| value.to_str()) == Some(session_id)
            || codex_session_service::read_session_meta(path)
                .is_some_and(|(id, _)| id == session_id)
    }

    fn read_latest(
        &self,
        path: &Path,
        from_offset: u64,
    ) -> Result<(Option<ContextObservation>, u64), String> {
        let (latest, offset) = codex_session_service::read_latest_context_usage(path, from_offset)?;
        let observation = latest.and_then(|value| {
            value.total_tokens.map(|used_tokens| ContextObservation {
                used_tokens,
                window_tokens: value.window_tokens,
                window_diagnostic: value.window_diagnostic,
                model: value.model,
            })
        });
        Ok((observation, offset))
    }

    fn source_tag(&self) -> &'static str {
        "codex-jsonl"
    }

    fn baseline_tokens(&self) -> u64 {
        CONTEXT_BASELINE_TOKENS
    }
}

/// Codex 记录目录：当前 CODEX_HOME（或 `~/.codex`），加上旧版隔离目录里的历史记录。
fn codex_session_roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut roots = vec![current_sessions_root(&home)];
    roots.extend(CodexStore.legacy_roots(&home));
    roots
}

fn decode_line(raw: &str, line_no: usize) -> Vec<TranscriptMessage> {
    claude_codex::decode_codex_line(raw, line_no)
        .into_iter()
        .collect()
}

impl TranscriptSource for CodexStore {
    fn find_file(&self, session_id: &str, _cwd: Option<&str>) -> Option<PathBuf> {
        claude_codex::find_codex_file(session_id, &codex_session_roots())
    }

    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String> {
        claude_codex::read_codex_messages(path)
    }

    fn line_decoder(&self) -> Option<LineDecoder> {
        Some(decode_line)
    }

    fn not_found_message(&self, session_id: &str) -> String {
        format!("no codex transcript for session {session_id}")
    }
}

impl From<CodexSession> for StoredSession {
    fn from(session: CodexSession) -> Self {
        Self {
            id: session.id,
            project_path: session.project_path,
            modified_at: session.modified_at,
            description: session.description,
        }
    }
}

impl ListSource for CodexStore {
    fn wsl(&self) -> WslListing {
        WslListing::Supported
    }

    fn list(&self, query: &ListQuery<'_>) -> Result<Vec<StoredSession>, String> {
        let sessions = match (query.wsl, query.project_path) {
            (true, Some(project)) => {
                codex_session_service::list_wsl_sessions(project, query.limit, query.wsl_distro)
            }
            (true, None) => {
                codex_session_service::list_all_wsl_sessions(query.limit, query.wsl_distro)
            }
            (false, Some(project)) => codex_session_service::list_sessions(project, query.limit),
            (false, None) => codex_session_service::list_all_sessions(query.limit),
        }?;
        Ok(sessions.into_iter().map(StoredSession::from).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_roots_discovers_isolated_sessions() {
        let temp = tempfile::tempdir().expect("temp dir");
        // 旧隔离目录的真实结构：<sessionId>/sessions（不是 <sessionId>/.codex/sessions）。
        let codex_home = temp
            .path()
            .join(".cache")
            .join("cc-panes")
            .join("codex-home");
        let sessions = codex_home.join("session-123").join("sessions");
        fs::create_dir_all(&sessions).expect("create isolated sessions dir");
        fs::create_dir_all(codex_home.join("session-without-sessions"))
            .expect("create unrelated isolated dir");

        assert_eq!(CodexStore.legacy_roots(temp.path()), vec![sessions]);
    }

    #[test]
    fn codex_cost_has_no_side_files() {
        let temp = tempfile::tempdir().expect("temp dir");
        let nested = temp.path().join("session-a/subagents");
        fs::create_dir_all(&nested).expect("create subagents dir");
        fs::write(nested.join("agent-1.jsonl"), "").expect("write side file");
        assert!(CodexStore
            .side_files(&temp.path().join("session-a.jsonl"))
            .is_empty());
    }

    #[test]
    fn session_file_matches_by_name_or_meta() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("rollout-x.jsonl");
        fs::write(
            &path,
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"abc\",\"cwd\":\"/w\"}}\n",
        )
        .expect("write rollout");

        assert!(CodexStore.is_session_file(&path, "rollout-x"));
        assert!(CodexStore.is_session_file(&path, "abc"));
        assert!(!CodexStore.is_session_file(&path, "bc"));
        assert_eq!(CodexStore.session_id(&path).as_deref(), Some("abc"));
    }

    #[test]
    fn session_id_falls_back_to_the_file_name() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("rollout-y.jsonl");
        fs::write(&path, "").expect("write rollout");

        assert_eq!(CodexStore.session_id(&path).as_deref(), Some("rollout-y"));
    }

    /// 只有一半 token 字段时算不出总量，不能拿残缺值当观测；偏移照样前进。
    #[test]
    fn context_without_a_total_is_no_observation() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("rollout.jsonl");
        let line = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"last_token_usage\":{\"input_tokens\":10}}}}\n";
        fs::write(&path, line).expect("write rollout");

        let (observation, offset) = CodexStore.read_latest(&path, 0).expect("read context");
        assert!(observation.is_none());
        assert_eq!(offset, line.len() as u64);
    }
}
