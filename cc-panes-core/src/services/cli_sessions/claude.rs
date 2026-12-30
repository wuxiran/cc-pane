//! Claude Code：`<配置目录>/projects/<编码后的项目路径>/<会话 id>.jsonl`。
use super::roots::plain;
use super::*;
use crate::services::agent_transcript::{claude_codex, decode_claude_line};
use crate::services::{claude_session_service, login_account, session_index_parser};
use crate::utils::is_claude_project_match;
use std::fs;

const MAX_SESSION_SIDE_FILES: usize = 2_000;

pub(super) struct ClaudeSessions;

impl CliSessionStore for ClaudeSessions {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn home_roots(&self, home: &Path) -> Vec<PathBuf> {
        self.dir_roots(&home.join(".claude"))
    }

    fn dir_roots(&self, dir: &Path) -> Vec<PathBuf> {
        vec![dir.join("projects")]
    }

    /// - 查找 / 索引：供应商配置目录、`CLAUDE_CONFIG_DIR`、`~/.claude`、额外账号目录、登录账号。
    /// - 列表 / 迁移：`CLAUDE_CONFIG_DIR`（没设则 `~/.claude`）、登录账号。迁移会移动文件，
    ///   不去碰别的工具管理的额外账号目录。
    /// - 用量：`~/.claude`、额外账号目录、登录账号。`CLAUDE_CONFIG_DIR` 不算：它随启动环境变，
    ///   历史总数会跟着跳。
    fn roots(&self, ctx: &RootContext, purpose: RootPurpose) -> Vec<SessionScanRoot> {
        let env_dir = ctx.env_dir("CLAUDE_CONFIG_DIR");
        let default_dir = ctx.home().map(|home| home.join(".claude"));
        let dirs: Vec<PathBuf> = match purpose {
            RootPurpose::Usage => default_dir
                .into_iter()
                .chain(ctx.extra_account_dirs(self.id()))
                .collect(),
            RootPurpose::List => env_dir.or(default_dir).into_iter().collect(),
            RootPurpose::Lookup | RootPurpose::Index => ctx
                .provider_config_dir()
                .map(Path::to_path_buf)
                .into_iter()
                .chain(env_dir)
                .chain(default_dir)
                .chain(ctx.extra_account_dirs(self.id()))
                .collect(),
        };
        let mut roots = plain(dirs.iter().flat_map(|dir| self.dir_roots(dir)));
        roots.extend(ctx.account_roots(self.id(), |dir| self.dir_roots(dir)));
        roots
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

    /// 只看当前生效的默认目录：这里靠项目目录 + 修改时间认，没有 id 可核对，
    /// 把别的账号并进来可能认错会话。
    fn detect_launch(&self, probe: &LaunchProbe) -> Result<Option<String>, String> {
        let ctx = RootContext::from_process();
        let root = session_roots(self, &ctx, RootPurpose::List)
            .into_iter()
            .next()
            .ok_or_else(|| "Cannot determine home directory".to_string())?;
        claude_session_service::detect_launch_session_in(
            &root.dir,
            probe.project_path,
            probe.workspace_path,
            probe.after_ts,
        )
    }

    fn last_prompt(&self, query: &LastPromptQuery) -> Result<Option<String>, String> {
        let ctx = RootContext::from_process_with_accounts();
        last_prompt_in(&session_roots(self, &ctx, RootPurpose::Lookup), query)
    }

    fn login_status(&self, probe: &LoginProbe) -> LoginAccountStatus {
        login_account::status::claude_status(
            probe.account_dir,
            probe.effective_dir,
            probe.home,
            probe.keychain,
        )
    }
}

pub(super) fn last_prompt_in(
    roots: &[SessionScanRoot],
    query: &LastPromptQuery,
) -> Result<Option<String>, String> {
    let file_name = format!("{}.jsonl", query.session_id);
    let file = roots.iter().find_map(|root| {
        fs::read_dir(&root.dir)
            .ok()?
            .flatten()
            .filter(|entry| {
                is_claude_project_match(&entry.file_name().to_string_lossy(), query.project_path)
            })
            .map(|entry| entry.path().join(&file_name))
            .find(|path| path.is_file())
    });
    let Some(file) = file else {
        return Ok(None);
    };
    let content = fs::read_to_string(file).map_err(|error| error.to_string())?;
    Ok(last_prompt::claude_last_prompt(&content))
}

impl SessionLister for ClaudeSessions {
    /// 只列本机；运行环境参数被忽略，返回里也就不带运行环境字段。
    fn runtime_fields(&self) -> ListedRuntimeFields {
        ListedRuntimeFields {
            runtime_kind: false,
            wsl_distro: false,
        }
    }

    fn list(&self, query: &SessionListQuery) -> Result<Vec<SessionListItem>, String> {
        if query.runtime != ListRuntime::Local {
            tracing::info!("Claude session list only covers this machine; ignoring WSL runtime");
        }
        list_items!(match query.project_path {
            Some(path) => claude_session_service::list_sessions(path, query.limit),
            None => claude_session_service::list_all_sessions(query.limit),
        })
    }
}

impl IndexReader for ClaudeSessions {
    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String> {
        session_index_parser::parse_claude_transcript(path)
    }

    /// 会话只在 `<project>/<session>.jsonl`；更深的是 `<session>/subagents/agent-*.jsonl` 这类
    /// 附属记录，旧版 Claude 则把 `agent-*.jsonl` 直接放在项目目录里。两者都不能 `--resume`。
    fn is_session_file(&self, root: &Path, path: &Path) -> bool {
        let is_agent = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("agent-"));
        !is_agent
            && path
                .strip_prefix(root)
                .is_ok_and(|rest| rest.components().count() <= 2)
    }

    fn accepts_learned_roots(&self) -> bool {
        true
    }

    /// `<root>/projects/<project>/<session>.jsonl` → `<root>/projects`。
    /// `rollout-` 开头的只可能是 Codex 的文件，碰巧放在 `projects/` 下也不认。
    fn root_of_transcript(&self, path: &Path) -> Option<PathBuf> {
        if path.file_name()?.to_str()?.starts_with("rollout-") {
            return None;
        }
        let projects = path.parent()?.parent()?;
        (projects.file_name()?.to_str()? == "projects").then(|| projects.to_path_buf())
    }
}

impl TranscriptReader for ClaudeSessions {
    fn locate(&self, ctx: &RootContext, session_id: &str, _cwd: Option<&str>) -> Option<PathBuf> {
        let roots = session_roots(self, ctx, RootPurpose::Lookup);
        claude_codex::find_claude_file(session_id, roots.iter().map(|root| root.dir.as_path()))
    }
    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String> {
        claude_codex::read_claude_messages(path)
    }
    fn decode_line(&self, raw: &str, line_no: usize) -> Vec<TranscriptMessage> {
        decode_claude_line(raw, line_no)
    }
}

impl ContextReader for ClaudeSessions {
    fn policy(&self) -> ContextPolicy {
        ContextPolicy {
            source: "claude-jsonl",
            reserved_tokens: 0,
            default_window: Some(
                crate::services::usage_stats_service::DEFAULT_CLAUDE_CONTEXT_TOKENS,
            ),
        }
    }

    fn read_latest(
        &self,
        path: &Path,
        from_offset: u64,
    ) -> Result<(Option<ContextObservation>, u64), String> {
        let (latest, offset) =
            claude_session_service::read_latest_context_usage(path, from_offset)?;
        let observation = latest.map(|value| ContextObservation {
            used_tokens: value
                .usage
                .token_input
                .saturating_add(value.usage.token_cache_read)
                .saturating_add(value.usage.token_cache_creation),
            window_tokens: value.window_tokens,
            window_diagnostic: value.window_diagnostic,
            model: value.model,
        });
        Ok((observation, offset))
    }

    fn is_session_file(&self, path: &Path, session_id: &str) -> bool {
        path.file_stem().and_then(|value| value.to_str()) == Some(session_id)
    }
}

impl CostReader for ClaudeSessions {
    fn is_relevant(&self, line: &str) -> bool {
        line.contains("\"usage\"")
    }

    fn ingest(&self, ledger: &mut CostLedger, line: &Value, path: &Path, offset: u64) {
        ledger.ingest_claude(line, path, offset);
    }

    /// 子 agent 记录在 `<session>/subagents/*.jsonl`，费用要算进这个会话。
    fn side_files(&self, main: &Path) -> Vec<PathBuf> {
        main.file_stem()
            .map(|stem| {
                collect_jsonl_files_limited(&main.with_file_name(stem), MAX_SESSION_SIDE_FILES)
            })
            .unwrap_or_default()
    }
}

impl UsageScanner for ClaudeSessions {
    fn label(&self) -> &'static str {
        "claude"
    }
    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        claude_session_service::scan_session_usage(path)
    }
    fn copies(&self) -> Option<&dyn SessionCopies> {
        Some(self)
    }
    fn session_id(&self, path: &Path) -> Option<String> {
        file_stem(path)
    }
}

impl SessionCopies for ClaudeSessions {
    fn scan(&self, copies: &[PathBuf]) -> Result<SessionUsageScan, String> {
        claude_session_service::scan_session_copies(copies)
    }
}
