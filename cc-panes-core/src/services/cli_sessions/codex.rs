//! Codex：`<CODEX_HOME>/sessions/YYYY/MM/DD/rollout-<时间>-<会话 id>.jsonl`。
use super::roots::plain;
use super::*;
use crate::services::agent_transcript::{claude_codex, decode_codex_line};
use crate::services::{
    codex_session_service, login_account, rate_limit_snapshot, session_index_parser,
};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};

/// Codex 自己占用的固定上下文，百分比按扣掉它之后的窗口算。
const CONTEXT_BASELINE: u64 = 12_000;

pub(super) struct CodexSessions;

/// 旧版 CC-Panes 给每个会话建的隔离目录：`~/.cache/cc-panes/codex-home/<sessionId>/sessions`
/// （不是 `<sessionId>/.codex/sessions`）。现已不再新建，历史记录还在。
fn legacy_isolated_roots(home: &Path) -> Vec<PathBuf> {
    let root = home.join(".cache").join("cc-panes").join("codex-home");
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path().join("sessions"))
        .filter(|path| path.is_dir())
        .collect()
}

impl CliSessionStore for CodexSessions {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn home_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.dir_roots(&home.join(".codex"))
    }

    fn dir_roots(&self, dir: &Path) -> Vec<PathBuf> {
        vec![dir.join("sessions")]
    }

    /// `CODEX_HOME`（没设则 `~/.codex`）+ 登录账号；查找时再加旧隔离目录。
    /// 用量统计总要扫 `~/.codex`：`CODEX_HOME` 可能是后来才设的，之前的用量还在那里。
    /// `CODEX_HOME` 与旧隔离目录由 `relocated_usage_root`、`legacy_usage_roots` 另外给出。
    fn roots(&self, ctx: &RootContext, purpose: RootPurpose) -> Vec<SessionScanRoot> {
        let default_dir = ctx.home().map(|home| home.join(".codex"));
        let dir = match purpose {
            RootPurpose::Usage => default_dir,
            _ => ctx.env_dir("CODEX_HOME").or(default_dir),
        };
        let mut roots = plain(dir.iter().flat_map(|dir| self.dir_roots(dir)));
        roots.extend(ctx.account_roots(self.id(), |dir| self.dir_roots(dir)));
        if purpose == RootPurpose::Lookup {
            roots.extend(ctx.home_roots(legacy_isolated_roots));
        }
        roots
    }

    fn relocated_usage_root(&self, ctx: &RootContext) -> Option<PathBuf> {
        let root = ctx.env_dir("CODEX_HOME")?.join("sessions");
        let known = self
            .roots(ctx, RootPurpose::Usage)
            .into_iter()
            .chain(ctx.home_roots(legacy_isolated_roots))
            .any(|known| same_dir(&known.dir, &root));
        (!known).then_some(root)
    }

    fn legacy_usage_roots(&self, home: &Path) -> Vec<PathBuf> {
        legacy_isolated_roots(home)
    }

    fn lister(&self) -> Option<&dyn SessionLister> {
        Some(self)
    }
    fn index_reader(&self) -> Option<&dyn IndexReader> {
        Some(self)
    }
    fn transcript_reader(&self) -> Option<&dyn TranscriptReader> {
        Some(self)
    }
    fn context_reader(&self) -> Option<&dyn ContextReader> {
        Some(self)
    }
    fn cost_reader(&self) -> Option<&dyn CostReader> {
        Some(self)
    }
    fn usage_scanner(&self) -> Option<&dyn UsageScanner> {
        Some(self)
    }

    fn detect_launch(&self, probe: &LaunchProbe) -> Result<Option<String>, String> {
        codex_session_service::detect_launch_session(
            probe.project_path,
            probe.workspace_path,
            probe.runtime_kind,
            probe.wsl_distro,
            probe.after_ts,
        )
    }

    fn last_prompt(&self, query: &LastPromptQuery) -> Result<Option<String>, String> {
        let sessions = if query.runtime_kind == Some("wsl") {
            codex_session_service::list_all_wsl_sessions(500, query.wsl_distro)?
        } else {
            codex_session_service::list_all_sessions(500)?
        };
        let Some(session) = sessions
            .into_iter()
            .find(|session| session.id == query.session_id)
        else {
            return Ok(None);
        };
        let file = File::open(&session.file_path).map_err(|error| error.to_string())?;
        // 流式传入，避免把整个 JSONL（长会话可达数十 MB）驻留内存
        Ok(last_prompt::codex_last_prompt(
            BufReader::new(file).lines().map_while(Result::ok),
        ))
    }

    fn login_status(&self, probe: &LoginProbe) -> LoginAccountStatus {
        login_account::status::codex_status(probe.effective_dir, probe.keychain)
    }
}

impl SessionLister for CodexSessions {
    fn list(&self, query: &SessionListQuery) -> Result<Vec<SessionListItem>, String> {
        list_items!(match (query.runtime, query.project_path) {
            (ListRuntime::Wsl { distro }, Some(path)) =>
                codex_session_service::list_wsl_sessions(path, query.limit, distro),
            (ListRuntime::Wsl { distro }, None) =>
                codex_session_service::list_all_wsl_sessions(query.limit, distro),
            (ListRuntime::Local, Some(path)) =>
                codex_session_service::list_sessions(path, query.limit),
            (ListRuntime::Local, None) => codex_session_service::list_all_sessions(query.limit),
        })
    }
}

impl IndexReader for CodexSessions {
    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String> {
        session_index_parser::parse_codex_transcript(path)
    }

    /// `<home>/sessions/YYYY/MM/DD/rollout-*.jsonl` → `<home>/sessions`
    fn accepts_learned_roots(&self) -> bool {
        true
    }

    fn root_of_transcript(&self, path: &Path) -> Option<PathBuf> {
        if !path.file_name()?.to_str()?.starts_with("rollout-") {
            return None;
        }
        path.ancestors()
            .skip(1)
            .find(|dir| dir.file_name().and_then(|name| name.to_str()) == Some("sessions"))
            .map(Path::to_path_buf)
    }

    /// Codex 应用起的会话名：`<home>/session_index.jsonl` 每行 `{id, thread_name}`。
    fn thread_names(&self, root: &Path) -> HashMap<String, String> {
        root.parent()
            .and_then(|home| fs::read_to_string(home.join("session_index.jsonl")).ok())
            .map(|text| parse_thread_names(&text))
            .unwrap_or_default()
    }
}

/// 后写覆盖先写。
pub(super) fn parse_thread_names(text: &str) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for line in text.lines() {
        let Ok(json) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let id = json.get("id").and_then(Value::as_str);
        let name = json
            .get("thread_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        if let (Some(id), Some(name)) = (id, name) {
            names.insert(id.to_string(), name.to_string());
        }
    }
    names
}

impl TranscriptReader for CodexSessions {
    fn locate(&self, ctx: &RootContext, session_id: &str, _cwd: Option<&str>) -> Option<PathBuf> {
        let roots = session_roots(self, ctx, RootPurpose::Lookup);
        claude_codex::find_codex_file(session_id, roots.iter().map(|root| root.dir.as_path()))
    }
    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String> {
        claude_codex::read_codex_messages(path)
    }
    fn decode_line(&self, raw: &str, line_no: usize) -> Vec<TranscriptMessage> {
        decode_codex_line(raw, line_no).into_iter().collect()
    }
}

impl ContextReader for CodexSessions {
    fn policy(&self) -> ContextPolicy {
        ContextPolicy {
            source: "codex-jsonl",
            reserved_tokens: CONTEXT_BASELINE,
            // 有效窗口 = 窗口 - 基线，没有真实窗口不能硬编。
            default_window: None,
        }
    }

    fn read_latest(
        &self,
        path: &Path,
        from_offset: u64,
    ) -> Result<(Option<ContextObservation>, u64), String> {
        let (latest, offset) = codex_session_service::read_latest_context_usage(path, from_offset)?;
        let observation = latest.and_then(|value| {
            Some(ContextObservation {
                used_tokens: value.total_tokens?,
                window_tokens: value.window_tokens,
                window_diagnostic: value.window_diagnostic,
                model: value.model,
            })
        });
        Ok((observation, offset))
    }

    fn is_session_file(&self, path: &Path, session_id: &str) -> bool {
        path.file_stem().and_then(|value| value.to_str()) == Some(session_id)
            || codex_session_service::read_session_meta(path)
                .is_some_and(|(id, _)| id == session_id)
    }
}

impl CostReader for CodexSessions {
    fn is_relevant(&self, line: &str) -> bool {
        line.contains("\"token_count\"") || line.contains("\"model\"")
    }
    fn ingest(&self, ledger: &mut CostLedger, line: &Value, _path: &Path, _offset: u64) {
        ledger.ingest_codex(line);
    }
    fn rate_limits(&self, line: &Value) -> Option<RateLimitSnapshot> {
        rate_limit_snapshot::codex_rate_limits_from_event(line)
    }
}

impl UsageScanner for CodexSessions {
    fn label(&self) -> &'static str {
        "codex"
    }
    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        codex_session_service::scan_session_usage(path)
    }
    fn session_id(&self, path: &Path) -> Option<String> {
        codex_session_service::read_session_meta(path)
            .map(|(session_id, _)| session_id)
            .or_else(|| file_stem(path))
    }
}
