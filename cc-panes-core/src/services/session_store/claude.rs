//! Claude 的会话数据：`<config>/projects/<项目>/<会话 id>.jsonl`。

use super::{
    jsonl, ContextObservation, ContextSource, CostDecoder, CostSource, IndexSource, LineDecoder,
    ListQuery, ListSource, SessionStore, StoredSession, Support, TranscriptSource, UsageSource,
    WslListing,
};
use crate::models::{ParsedSessionTranscript, SessionUsageScan, TranscriptMessage};
use crate::services::agent_transcript::claude_codex;
use crate::services::claude_session_service;
use crate::services::session_cost::{CallTokens, RecordedCall, UNKNOWN_MODEL};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_SESSION_SIDE_FILES: usize = 2_000;

/// Claude Code。
pub(super) struct ClaudeStore;

impl SessionStore for ClaudeStore {
    fn cli(&self) -> &'static str {
        "claude"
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

// ---- 根目录 ----

fn default_projects_dir(home: &Path) -> PathBuf {
    home.join(".claude").join("projects")
}

/// Claude 的 transcript 跟着会话自己的 `CLAUDE_CONFIG_DIR` 走，而这个变量可能只存在于
/// CLI 进程里（账号切换工具 reclaude 就是这样），应用进程看不到。所以除默认目录外，
/// 还要找 Provider 配置目录和 reclaude 的账号目录。按 session UUID 精确匹配文件名，
/// 多找几个目录不会认错会话。
pub(crate) fn claude_project_roots(
    home: &Path,
    env_config_dir: Option<PathBuf>,
    provider_config_dir: Option<PathBuf>,
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = provider_config_dir
        .into_iter()
        .chain(env_config_dir)
        .map(|dir| dir.join("projects"))
        .collect();
    roots.push(default_projects_dir(home));
    let reclaude_accounts = home.join(".rec").join("claude").join("accounts");
    if let Ok(accounts) = fs::read_dir(reclaude_accounts) {
        let mut account_roots: Vec<PathBuf> = accounts
            .flatten()
            .map(|account| account.path().join("config").join("projects"))
            .collect();
        account_roots.sort();
        roots.extend(account_roots);
    }
    roots.dedup();
    roots
}

/// 不绑定具体 Provider 时的 Claude 记录目录（Provider 专属 config_dir 需调用方自行补充）。
fn claude_session_roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    claude_project_roots(
        &home,
        std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from),
        None,
    )
}

// ---- 索引 ----

impl IndexSource for ClaudeStore {
    fn local_root(&self, home: &Path) -> PathBuf {
        default_projects_dir(home)
    }

    fn env_root(&self) -> Option<PathBuf> {
        std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|value| !value.is_empty())
            .map(|dir| PathBuf::from(dir).join("projects"))
    }

    fn account_root(&self, account_dir: &Path) -> Option<PathBuf> {
        Some(account_dir.join("projects"))
    }

    /// `<root>/projects/<project>/<session>.jsonl` → `<root>/projects`
    fn root_of_transcript(&self, path: &Path) -> Option<PathBuf> {
        // `rollout-` 是 Codex 的文件名，哪怕它恰好放在 projects 目录下。
        if !jsonl::is_jsonl(path) || path.file_name()?.to_str()?.starts_with("rollout-") {
            return None;
        }
        let projects = path.parent()?.parent()?;
        (projects.file_name().and_then(|name| name.to_str()) == Some("projects"))
            .then(|| projects.to_path_buf())
    }

    fn parse(&self, path: &Path) -> Result<ParsedSessionTranscript, String> {
        let session_id = jsonl::file_stem(path).unwrap_or_default();
        let mut cwd = String::new();
        let mut first_prompt = String::new();
        let mut titles = ClaudeTitles::default();
        let mut message_count = 0u64;
        let bytes_read = jsonl::for_each_json(path, |json| {
            titles.observe(json);
            parse_claude_line(json, &mut cwd, &mut first_prompt, &mut message_count);
        })?;
        if session_id.is_empty() {
            return Err("Session id is missing from transcript".to_string());
        }
        let (last_summary, tail_bytes) = jsonl::last_summary(path, claude_summary)?;
        Ok(ParsedSessionTranscript {
            session_id,
            cwd,
            header_timestamp: None,
            first_prompt,
            title: titles.resolve(),
            last_summary,
            message_count,
            bytes_read: bytes_read + tail_bytes,
        })
    }
}

/// Claude Code 自己往转录里写的标题：`ai-title`（首条消息后自动生成，即 `/resume` 列表里的标题）
/// 与 `agent-name`（会话命名）、`custom-title`（`/rename` 手动改名）。都可能多次出现，
/// 取最后一次；优先级 custom-title > agent-name > ai-title。
#[derive(Default)]
struct ClaudeTitles {
    ai_title: String,
    agent_name: String,
    custom_title: String,
}

impl ClaudeTitles {
    fn observe(&mut self, json: &Value) {
        let (slot, key) = match json.get("type").and_then(Value::as_str) {
            Some("ai-title") => (&mut self.ai_title, "aiTitle"),
            Some("agent-name") => (&mut self.agent_name, "agentName"),
            Some("custom-title") => (&mut self.custom_title, "customTitle"),
            _ => return,
        };
        if let Some(value) = json
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            *slot = jsonl::truncate_text(value);
        }
    }

    fn resolve(self) -> String {
        [self.custom_title, self.agent_name, self.ai_title]
            .into_iter()
            .find(|title| !title.is_empty())
            .unwrap_or_default()
    }
}

fn parse_claude_line(
    json: &Value,
    cwd: &mut String,
    first_prompt: &mut String,
    message_count: &mut u64,
) {
    if cwd.is_empty() {
        *cwd = json
            .get("cwd")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
    }
    let role = json.get("type").and_then(Value::as_str);
    if !matches!(role, Some("user" | "assistant")) {
        return;
    }
    *message_count += 1;
    if role == Some("user") && first_prompt.is_empty() && json.get("data").is_none() {
        if let Some(text) = claude_message_text(json).filter(|text| !skip_claude_prompt(text)) {
            *first_prompt = jsonl::truncate_text(&text);
        }
    }
}

fn claude_summary(json: &Value) -> Option<String> {
    matches!(
        json.get("type").and_then(Value::as_str),
        Some("user" | "assistant")
    )
    .then(|| claude_message_text(json))
    .flatten()
}

fn claude_message_text(json: &Value) -> Option<String> {
    jsonl::content_text(json.get("message")?.get("content")?)
}

fn skip_claude_prompt(text: &str) -> bool {
    text.starts_with("[Request interrupted")
        || text.starts_with("Implement the following plan")
        || text.chars().count() < 5
}

// ---- 用量 ----

impl UsageSource for ClaudeStore {
    fn label(&self) -> &'static str {
        "claude"
    }

    fn roots(&self, home: &Path, _use_env: bool) -> Vec<PathBuf> {
        vec![default_projects_dir(home)]
    }

    fn account_roots(&self, account_dir: &Path) -> Vec<PathBuf> {
        vec![account_dir.join("projects")]
    }

    fn scan(&self, path: &Path) -> Result<SessionUsageScan, String> {
        claude_session_service::scan_session_usage(path)
    }

    fn session_id(&self, path: &Path) -> Option<String> {
        jsonl::file_stem(path)
    }
}

// ---- 上下文占用 ----

impl ContextSource for ClaudeStore {
    fn local_roots(
        &self,
        home: &Path,
        provider_config_dir: &dyn Fn() -> Option<PathBuf>,
    ) -> Vec<PathBuf> {
        claude_project_roots(
            home,
            std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from),
            provider_config_dir(),
        )
    }

    fn wsl_root(&self, wsl_home: &Path) -> PathBuf {
        default_projects_dir(wsl_home)
    }

    fn is_session_file(&self, path: &Path, session_id: &str) -> bool {
        path.file_stem().and_then(|value| value.to_str()) == Some(session_id)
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

    fn source_tag(&self) -> &'static str {
        "claude-jsonl"
    }

    fn default_window_tokens(&self) -> Option<u64> {
        Some(crate::services::usage_stats_service::DEFAULT_CLAUDE_CONTEXT_TOKENS)
    }
}

// ---- 费用 ----

impl CostSource for ClaudeStore {
    fn side_files(&self, main: &Path) -> Vec<PathBuf> {
        session_side_files(main)
    }

    fn decoder(&self) -> Box<dyn CostDecoder> {
        Box::new(ClaudeCostDecoder)
    }
}

/// Claude 把子 agent 记录放在 `<session>/subagents/*.jsonl`，费用要算进这个会话。
fn session_side_files(main: &Path) -> Vec<PathBuf> {
    let Some(stem) = main.file_stem() else {
        return Vec::new();
    };
    jsonl::collect_jsonl_files_limited(&main.with_file_name(stem), MAX_SESSION_SIDE_FILES)
}

/// 每行自带模型与用量，不需要跨行状态。
#[derive(Debug)]
struct ClaudeCostDecoder;

impl CostDecoder for ClaudeCostDecoder {
    /// 同一响应会写多行（流式），键相同，以后到的为准。
    fn decode(&mut self, line: &str, path: &Path, offset: u64) -> Option<(String, RecordedCall)> {
        if !line.contains("\"usage\"") {
            return None;
        }
        let json = serde_json::from_str::<Value>(line).ok()?;
        if json.get("type").and_then(Value::as_str) != Some("assistant") {
            return None;
        }
        let message = json.get("message")?;
        let usage = message.get("usage")?;
        let model = message
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(UNKNOWN_MODEL);
        // Claude Code 本地合成的错误消息，没有真实请求。
        if model == "<synthetic>" {
            return None;
        }
        let key = match message.get("id").and_then(Value::as_str) {
            Some(id) => format!(
                "{id}:{}",
                json.get("requestId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ),
            None => format!("{}:{offset}", path.display()),
        };
        let call = RecordedCall {
            model: model.to_string(),
            tokens: claude_call_tokens(usage),
        };
        Some((key, call))
    }
}

fn claude_call_tokens(usage: &Value) -> CallTokens {
    let breakdown = usage.get("cache_creation");
    let write_long = breakdown.map_or(0, |value| u64_field(value, "ephemeral_1h_input_tokens"));
    let breakdown_short =
        breakdown.map_or(0, |value| u64_field(value, "ephemeral_5m_input_tokens"));
    // 旧版 transcript 没有 TTL 明细，未归类的写入按 5 分钟价算。
    let unclassified = u64_field(usage, "cache_creation_input_tokens")
        .saturating_sub(write_long)
        .saturating_sub(breakdown_short);
    CallTokens {
        input: u64_field(usage, "input_tokens"),
        write_short: breakdown_short.saturating_add(unclassified),
        write_long,
        read: u64_field(usage, "cache_read_input_tokens"),
        output: u64_field(usage, "output_tokens"),
        web_searches: usage
            .pointer("/server_tool_use/web_search_requests")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        fast_mode: usage.get("speed").and_then(Value::as_str) == Some("fast"),
        us_geo: usage.get("inference_geo").and_then(Value::as_str) == Some("us"),
    }
}

fn u64_field(value: &Value, name: &str) -> u64 {
    value.get(name).and_then(Value::as_u64).unwrap_or(0)
}

// ---- 对话记录 ----

impl TranscriptSource for ClaudeStore {
    fn find_file(&self, session_id: &str, _cwd: Option<&str>) -> Option<PathBuf> {
        claude_codex::find_claude_file(session_id, &claude_session_roots())
    }

    fn read(&self, path: &Path) -> Result<Vec<TranscriptMessage>, String> {
        claude_codex::read_claude_messages(path)
    }

    fn line_decoder(&self) -> Option<LineDecoder> {
        Some(claude_codex::decode_claude_line)
    }

    fn not_found_message(&self, session_id: &str) -> String {
        format!("no claude transcript for session {session_id}")
    }
}

// ---- 列表 ----

impl ListSource for ClaudeStore {
    fn wsl(&self) -> WslListing {
        WslListing::Ignored
    }

    fn list(&self, query: &ListQuery<'_>) -> Result<Vec<StoredSession>, String> {
        let sessions = match query.project_path {
            Some(project_path) => claude_session_service::list_sessions(project_path, query.limit),
            None => claude_session_service::list_all_sessions(query.limit),
        }?;
        Ok(sessions
            .into_iter()
            .map(|session| StoredSession {
                id: session.id,
                project_path: session.project_path,
                modified_at: session.modified_at,
                description: session.description,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_root_is_the_projects_dir() {
        assert_eq!(
            ClaudeStore.root_of_transcript(Path::new(
                "/u/.rec/claude/accounts/1/config/projects/-Users-x-repo/abc.jsonl",
            )),
            Some(PathBuf::from("/u/.rec/claude/accounts/1/config/projects"))
        );
    }

    #[test]
    fn unrelated_paths_are_ignored() {
        for path in [
            "/tmp/a/b/c.jsonl",
            "/u/projects/x/abc.json",
            "/u/projects/x/rollout-2026-11-20T01-02-03-abc.jsonl",
        ] {
            assert_eq!(
                ClaudeStore.root_of_transcript(Path::new(path)),
                None,
                "{path}"
            );
        }
    }

    #[test]
    fn claude_titles_prefer_manual_name_then_latest_ai_title() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc.jsonl");
        fs::write(
            &path,
            concat!(
                "{\"type\":\"user\",\"cwd\":\"/w\",\"message\":{\"role\":\"user\",\"content\":\"帮我做个空白的授权委托书\"}}\n",
                "{\"type\":\"ai-title\",\"aiTitle\":\"旧标题\"}\n",
                "{\"type\":\"ai-title\",\"aiTitle\":\"起草授权委托书\"}\n",
            ),
        )
        .unwrap();
        let parsed = ClaudeStore.parse(&path).unwrap();
        assert_eq!(parsed.title, "起草授权委托书");
        assert_eq!(parsed.first_prompt, "帮我做个空白的授权委托书");

        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("{\"type\":\"agent-name\",\"agentName\":\"我的命名\"}\n");
        fs::write(&path, &text).unwrap();
        assert_eq!(ClaudeStore.parse(&path).unwrap().title, "我的命名");

        text.push_str("{\"type\":\"custom-title\",\"customTitle\":\"手动改名\"}\n");
        text.push_str("{\"type\":\"agent-name\",\"agentName\":\"之后的命名\"}\n");
        fs::write(&path, &text).unwrap();
        assert_eq!(ClaudeStore.parse(&path).unwrap().title, "手动改名");
    }

    #[test]
    fn claude_roots_include_every_place_a_transcript_can_live() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let account_b = home.join(".rec/claude/accounts/222/config/projects");
        let account_a = home.join(".rec/claude/accounts/111/config/projects");
        fs::create_dir_all(&account_a).unwrap();
        fs::create_dir_all(&account_b).unwrap();

        let roots = claude_project_roots(
            home,
            Some(PathBuf::from("/env-config")),
            Some(PathBuf::from("/provider-config")),
        );

        assert_eq!(
            roots,
            vec![
                PathBuf::from("/provider-config/projects"),
                PathBuf::from("/env-config/projects"),
                home.join(".claude/projects"),
                account_a,
                account_b,
            ]
        );
    }

    #[test]
    fn claude_roots_default_to_home_without_overrides() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(
            claude_project_roots(temp.path(), None, None),
            vec![temp.path().join(".claude/projects")]
        );
    }

    #[test]
    fn side_files_are_the_subagent_transcripts_of_that_session_only() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("session-a.jsonl");
        let subagents = temp.path().join("session-a/subagents");
        let other = temp.path().join("session-b/subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(&main, "").unwrap();
        fs::write(subagents.join("agent-1.jsonl"), "").unwrap();
        fs::write(subagents.join("agent-1.meta.json"), "").unwrap();
        fs::write(other.join("agent-2.jsonl"), "").unwrap();

        let files = session_side_files(&main);
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("session-a/subagents/agent-1.jsonl"));
    }
}
