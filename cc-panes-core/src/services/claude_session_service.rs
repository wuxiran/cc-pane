//! Claude Session Service — 从 ~/.claude/projects/ 读取 Claude Code 历史会话
//!
//! 提供按项目或全局列举 Claude 会话的能力，供 Tauri Command 和 MCP 共用。
//! 除默认目录外，也扫各登录账号目录（`CLAUDE_CONFIG_DIR` 指向的 `<账号目录>/projects`），
//! 条目带上账号归属；同一会话 id 只保留最新的一条。

use crate::models::{SessionUsageScan, UsageEntry};
use crate::services::login_account::SessionScanRoot;
use crate::utils::{encode_claude_project_path, is_claude_project_match};
use chrono::{DateTime, Local};
use serde::Serialize;
use serde_json::Value;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tracing::warn;

#[derive(Debug, Serialize, Clone)]
pub struct ClaudeSession {
    pub id: String,
    pub project_path: String,
    pub modified_at: u64,
    pub file_path: String,
    pub description: String,
    /// 会话所在的登录账号（默认目录里的会话为空）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LatestContextUsage {
    pub usage: UsageEntry,
    pub model: Option<String>,
    pub window_tokens: Option<u64>,
    pub window_diagnostic: Option<String>,
}

const MAX_CONTEXT_USAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_CONTEXT_USAGE_LINE_BYTES: usize = 1024 * 1024;
const MAX_CONTEXT_USAGE_LINES: usize = 100_000;

/// 从会话文件中提取描述（优先从用户消息的 content 字符串）
fn extract_session_description(file_path: &PathBuf) -> String {
    let file = match File::open(file_path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };

    let reader = BufReader::new(file);

    for line in reader.lines().take(100) {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue,
        };

        let parsed: Result<Value, _> = serde_json::from_str(&line);
        if let Ok(json) = parsed {
            if json.get("type").and_then(|t| t.as_str()) != Some("user") {
                continue;
            }

            // 跳过 progress 类型（agent 内部消息）
            if json.get("data").is_some() {
                continue;
            }

            if let Some(message) = json.get("message") {
                // 情况1: content 是字符串
                if let Some(content) = message.get("content").and_then(|c| c.as_str()) {
                    if content.starts_with("[Request interrupted")
                        || content.starts_with("Implement the following plan")
                        || content.len() < 5
                    {
                        continue;
                    }

                    let desc: String = content.chars().take(80).collect();
                    if desc.len() < content.len() {
                        return format!("{}...", desc);
                    }
                    return desc;
                }

                // 情况2: content 是数组
                if let Some(content_arr) = message.get("content").and_then(|c| c.as_array()) {
                    for item in content_arr {
                        if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                            if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                                if text.starts_with("[Request interrupted")
                                    || text.contains("tool_use_id")
                                    || text.len() < 5
                                {
                                    continue;
                                }

                                let desc: String = text.chars().take(80).collect();
                                if desc.len() < text.len() {
                                    return format!("{}...", desc);
                                }
                                return desc;
                            }
                        }
                    }
                }
            }
        }
    }

    String::new()
}

/// 解析会话文件
fn parse_session_file(file_path: &PathBuf, project_path: &str) -> Option<ClaudeSession> {
    let file_name = file_path.file_stem()?.to_string_lossy().to_string();

    let metadata = fs::metadata(file_path).ok()?;
    let modified = metadata.modified().ok()?;
    let modified_at = modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_secs();

    let description = extract_session_description(file_path);

    Some(ClaudeSession {
        id: file_name,
        project_path: project_path.to_string(),
        modified_at,
        file_path: file_path.to_string_lossy().to_string(),
        description,
        account_id: None,
        account_name: None,
    })
}

/// 当前默认目录 + 各登录账号目录下的 `projects`（规则见 `cli_sessions`）。
pub fn claude_projects_roots() -> Vec<SessionScanRoot> {
    crate::services::cli_sessions::listed_roots("claude")
}

/// 反查某次启动产生的会话 id：看 `<projects>/<编码后的路径>/*.jsonl`，工作空间路径优先，
/// 取 `after_ts` 之后改动过的最新一个。
pub(crate) fn detect_launch_session_in(
    projects_root: &Path,
    project_path: &str,
    workspace_path: Option<&str>,
    after_ts: &str,
) -> Result<Option<String>, String> {
    let after = DateTime::parse_from_rfc3339(after_ts)
        .map_err(|error| format!("Invalid timestamp: {error}"))?;
    let newest_in = |path: &str| {
        fs::read_dir(projects_root.join(encode_claude_project_path(path)))
            .ok()?
            .flatten()
            .filter_map(|entry| {
                let file = entry.path();
                let id = file.file_stem()?.to_str()?.to_string();
                if file.extension()? != "jsonl" || uuid::Uuid::parse_str(&id).is_err() {
                    return None;
                }
                let modified = entry.metadata().ok()?.modified().ok()?;
                (DateTime::<chrono::Utc>::from(modified) >= after).then_some((modified, id))
            })
            .max_by_key(|(modified, _)| *modified)
            .map(|(_, id)| id)
    };
    Ok(workspace_path
        .into_iter()
        .chain([project_path])
        .find_map(newest_in))
}

/// 列出指定项目的 Claude 会话历史
pub fn list_sessions(project_path: &str, limit: usize) -> Result<Vec<ClaudeSession>, String> {
    list_sessions_in(&claude_projects_roots(), project_path, limit)
}

/// 列出所有项目的 Claude 会话历史
pub fn list_all_sessions(limit: usize) -> Result<Vec<ClaudeSession>, String> {
    list_all_sessions_in(&claude_projects_roots(), limit)
}

/// 在给定的若干 `projects` 根下列出某个项目的会话。
pub fn list_sessions_in(
    roots: &[SessionScanRoot],
    project_path: &str,
    limit: usize,
) -> Result<Vec<ClaudeSession>, String> {
    let sessions = scan_roots(roots, |dir_name| {
        is_claude_project_match(dir_name, project_path).then(|| project_path.to_string())
    });
    Ok(finish(sessions, limit))
}

/// 在给定的若干 `projects` 根下列出全部会话（`project_path` 为编码后的目录名）。
pub fn list_all_sessions_in(
    roots: &[SessionScanRoot],
    limit: usize,
) -> Result<Vec<ClaudeSession>, String> {
    let sessions = scan_roots(roots, |dir_name| Some(dir_name.to_string()));
    Ok(finish(sessions, limit))
}

/// 扫各根下的项目目录；`project_of` 返回 `None` 的目录跳过。读不了的根静默跳过。
fn scan_roots(
    roots: &[SessionScanRoot],
    project_of: impl Fn(&str) -> Option<String>,
) -> Vec<ClaudeSession> {
    let mut sessions = Vec::new();
    for root in roots {
        let Ok(entries) = fs::read_dir(&root.dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(dir_name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            let Some(project_path) = project_of(&dir_name) else {
                continue;
            };
            let Ok(files) = fs::read_dir(&path) else {
                continue;
            };
            for file in files.flatten() {
                let file_path = file.path();
                if file_path.extension().is_none_or(|e| e != "jsonl") {
                    continue;
                }
                if let Some(mut session) = parse_session_file(&file_path, &project_path) {
                    session.account_id = root.account_id.clone();
                    session.account_name = root.account_name.clone();
                    sessions.push(session);
                }
            }
        }
    }
    sessions
}

/// 按修改时间倒序、按会话 id 去重（保留最新的一条）、截断。
fn finish(mut sessions: Vec<ClaudeSession>, limit: usize) -> Vec<ClaudeSession> {
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_at));
    let mut seen = std::collections::HashSet::new();
    sessions.retain(|session| seen.insert(session.id.clone()));
    sessions.truncate(limit);
    sessions
}

pub fn read_session_usage(
    jsonl_path: &Path,
    from_byte_offset: u64,
) -> Result<(Vec<UsageEntry>, u64), String> {
    let mut usage = ClaudeUsageScan::default();
    let offset = usage.read(jsonl_path, from_byte_offset)?;
    Ok((usage.finish().entries, offset))
}

/// 完整扫描一份 Claude 转录：用量（按 message.id 去重）+ 用户提问 + 时间跨度。
pub fn scan_session_usage(jsonl_path: &Path) -> Result<SessionUsageScan, String> {
    scan_session_copies(&[jsonl_path.to_path_buf()])
}

/// 同一会话的几份副本合成一次扫描：每条消息只算一次，各副本独有的消息都算上。
/// 换账号时会复制会话文件，之后每一份都可能各自续写，所以不能只取最长的一份。
pub fn scan_session_copies(copies: &[PathBuf]) -> Result<SessionUsageScan, String> {
    let mut usage = ClaudeUsageScan::default();
    for path in copies {
        usage.read(path, 0)?;
    }
    Ok(usage.finish())
}

/// 一条记录的身份，副本之间相同。
#[derive(PartialEq, Eq, Hash)]
enum RecordKey {
    Message(String, Option<String>),
    Uuid(String),
    /// 没有 id 的旧格式：整行内容的哈希，加上它在本文件里第几次出现。
    /// 同一文件里重复的行照旧各算一次，副本之间按次序对上。
    Line(u64, usize),
}

#[derive(Default)]
struct ClaudeUsageScan {
    scan: SessionUsageScan,
    /// 值为 `entries` 下标与提供该值的文件序号。
    entry_by_key: HashMap<RecordKey, (usize, usize)>,
    seen_prompts: HashSet<RecordKey>,
    files_read: usize,
    saw_sidechain: bool,
    saw_main: bool,
}

impl ClaudeUsageScan {
    /// 从 `from_byte_offset` 读到最后一个完整行，返回读到的位置。
    fn read(&mut self, jsonl_path: &Path, from_byte_offset: u64) -> Result<u64, String> {
        let mut file = File::open(jsonl_path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        let mut offset = from_byte_offset.min(len);
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| e.to_string())?;

        self.files_read += 1;
        let mut reader = BufReader::new(file);
        let mut repeated_lines: HashMap<u64, usize> = HashMap::new();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let read = reader
                .read_until(b'\n', &mut buf)
                .map_err(|e| e.to_string())?;
            if read == 0 || !buf.ends_with(b"\n") {
                return Ok(offset);
            }
            let line_offset = offset;
            offset += read as u64;

            let line = String::from_utf8_lossy(&buf);
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(json) => self.observe(&json, || {
                    let mut hasher = DefaultHasher::new();
                    trimmed.hash(&mut hasher);
                    let hash = hasher.finish();
                    let seen = repeated_lines.entry(hash).or_default();
                    *seen += 1;
                    RecordKey::Line(hash, *seen)
                }),
                Err(error) => {
                    warn!(
                        path = %jsonl_path.display(),
                        offset = line_offset,
                        err = %error,
                        "Skipping invalid Claude jsonl line"
                    );
                }
            }
        }
    }

    fn observe(&mut self, json: &Value, line_key: impl FnOnce() -> RecordKey) {
        if matches!(
            json.get("type").and_then(Value::as_str),
            Some("user" | "assistant")
        ) {
            if json.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                self.saw_sidechain = true;
            } else {
                self.saw_main = true;
            }
        }
        if let Some(ms) = json
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(parse_timestamp_ms)
        {
            self.scan.observe_timestamp(ms);
        }
        // 只有 `type: user` 会是提问，用量只在 assistant 行，一行不会两样都占。
        if is_claude_user_prompt(json) {
            let key = json
                .get("uuid")
                .and_then(Value::as_str)
                .map_or_else(line_key, |uuid| RecordKey::Uuid(uuid.to_string()));
            if self.seen_prompts.insert(key) {
                self.scan.turn_dates.push(usage_date(json));
            }
        } else if let Some(entry) = extract_claude_usage(json).filter(|entry| !entry.is_empty()) {
            self.record(
                claude_usage_dedup_key(json)
                    .map_or_else(line_key, |(id, request)| RecordKey::Message(id, request)),
                entry,
            );
        }
    }

    /// 去重：Claude Code 把同一条 assistant 消息按 content block 拆成多行写入，
    /// 每行都带同一个 message.id 和同一份 usage；流式渐进更新也会重写同 id 行。
    /// 不按 (message.id, requestId) 去重会重复计数（实测可虚高 2 倍以上）。
    /// 同一文件里后写覆盖先写——渐进更新的最后一行才是该消息的最终 usage；
    /// 副本之间没有先后可言，取数字大的（另一份可能在消息写完之前就被复制走了）。
    fn record(&mut self, key: RecordKey, entry: UsageEntry) {
        let file = self.files_read;
        match self.entry_by_key.entry(key) {
            Entry::Occupied(mut slot) => {
                let (index, owner) = *slot.get();
                let current = &mut self.scan.entries[index];
                if owner == file || entry.token_total() > current.token_total() {
                    *current = entry;
                    slot.insert((index, file));
                }
            }
            Entry::Vacant(slot) => {
                slot.insert((self.scan.entries.len(), file));
                self.scan.entries.push(entry);
            }
        }
    }

    fn finish(mut self) -> SessionUsageScan {
        // 只有子代理消息、没有主线消息的文件才是子代理转录；
        // 旧版 Claude Code 把 sidechain 行写进主会话文件，那种文件仍是主会话。
        self.scan.is_sidechain = self.saw_sidechain && !self.saw_main;
        self.scan
    }
}

fn block_type(block: &Value) -> Option<&str> {
    block.get("type").and_then(Value::as_str)
}

/// 真人输入的一条 prompt：`type: user`，排除工具结果、元消息、子代理、
/// 压缩摘要、本地命令输出与中断标记。
pub(crate) fn is_claude_user_prompt(json: &Value) -> bool {
    if json.get("type").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let flagged = |name: &str| json.get(name).and_then(Value::as_bool) == Some(true);
    if flagged("isMeta") || flagged("isSidechain") || flagged("isCompactSummary") {
        return false;
    }
    let Some(content) = json.pointer("/message/content") else {
        return false;
    };
    let text = match content {
        Value::String(text) => text.as_str(),
        Value::Array(blocks) => {
            if blocks
                .iter()
                .any(|block| block_type(block) == Some("tool_result"))
            {
                return false;
            }
            match blocks.iter().find_map(|block| {
                (block_type(block) == Some("text"))
                    .then(|| block.get("text").and_then(Value::as_str))
                    .flatten()
            }) {
                Some(text) => text,
                None => {
                    return blocks
                        .iter()
                        .any(|block| block_type(block) == Some("image"))
                }
            }
        }
        _ => return false,
    };
    let text = text.trim_start();
    !text.is_empty()
        && !text.starts_with("<local-command-")
        && !text.starts_with("[Request interrupted")
}

/// Read the latest assistant usage observation without turning it into a historical sum.
pub fn read_latest_context_usage(
    jsonl_path: &Path,
    from_byte_offset: u64,
) -> Result<(Option<LatestContextUsage>, u64), String> {
    let file = File::open(jsonl_path).map_err(|error| error.to_string())?;
    let len = file.metadata().map_err(|error| error.to_string())?.len();
    if len > MAX_CONTEXT_USAGE_FILE_BYTES {
        return Err("context usage file exceeds read limit".to_string());
    }
    let start = from_byte_offset.min(len);
    let mut file = file;
    file.seek(SeekFrom::Start(start))
        .map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(file);
    let mut offset = start;
    let mut latest: Option<LatestContextUsage> = None;
    let mut lines_read = 0usize;

    loop {
        if lines_read >= MAX_CONTEXT_USAGE_LINES {
            break;
        }
        let mut buffer = Vec::new();
        let read = reader
            .read_until(b'\n', &mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 || !buffer.ends_with(b"\n") {
            break;
        }
        lines_read += 1;
        if buffer.len() > MAX_CONTEXT_USAGE_LINE_BYTES {
            offset = offset.saturating_add(read as u64);
            continue;
        }
        offset = offset.saturating_add(read as u64);
        let line = String::from_utf8_lossy(&buffer);
        if line.trim().is_empty() {
            continue;
        }
        let json: Value = match serde_json::from_str(&line) {
            Ok(json) => json,
            Err(_) => continue,
        };
        let Some(usage) = extract_claude_context_usage(&json) else {
            continue;
        };
        let model = json
            .get("message")
            .and_then(|message| message.get("model"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let (window_tokens, window_diagnostic) = extract_claude_context_window(&json);
        latest = Some(LatestContextUsage {
            usage,
            model,
            window_tokens,
            window_diagnostic,
        });
    }

    Ok((latest, offset))
}

fn claude_usage_dedup_key(json: &Value) -> Option<(String, Option<String>)> {
    let message_id = json.get("message")?.get("id")?.as_str()?.to_string();
    let request_id = json
        .get("requestId")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    Some((message_id, request_id))
}

fn extract_claude_usage(json: &Value) -> Option<UsageEntry> {
    let usage = json.get("message")?.get("usage")?;
    Some(UsageEntry {
        date: usage_date(json),
        token_input: number_field(usage, &["input_tokens"]),
        token_output: number_field(usage, &["output_tokens"]),
        token_cache_read: number_field(usage, &["cache_read_input_tokens"]),
        token_cache_creation: number_field(usage, &["cache_creation_input_tokens"]),
        model: json
            .pointer("/message/model")
            .and_then(Value::as_str)
            .filter(|model| !model.is_empty() && *model != "<synthetic>")
            .map(str::to_string),
    })
}

// Context usage is user-facing state, so malformed numeric fields must not be
// silently converted to a real zero observation.
fn extract_claude_context_usage(json: &Value) -> Option<UsageEntry> {
    let usage = json.get("message")?.get("usage")?;
    let input = strict_number_field(usage, "input_tokens")?;
    let output = strict_optional_number_field(usage, "output_tokens")?;
    let cache_read = strict_optional_number_field(usage, "cache_read_input_tokens")?;
    let cache_creation = strict_optional_number_field(usage, "cache_creation_input_tokens")?;
    Some(UsageEntry {
        date: usage_date(json),
        token_input: input,
        token_output: output,
        token_cache_read: cache_read,
        token_cache_creation: cache_creation,
        model: None,
    })
}

fn extract_claude_context_window(json: &Value) -> (Option<u64>, Option<String>) {
    let message = json.get("message");
    let usage = message.and_then(|value| value.get("usage"));
    let metadata = json.get("metadata");
    let mut window_tokens = None;
    let mut invalid_candidate = false;
    for value in [Some(json), message, usage, metadata].into_iter().flatten() {
        for name in [
            "context_window",
            "context_window_tokens",
            "max_context_tokens",
        ] {
            let Some(candidate) = value.get(name) else {
                continue;
            };
            match candidate.as_u64() {
                Some(window) if window >= 1_000 && window_tokens.is_none() => {
                    window_tokens = Some(window);
                }
                Some(window) if window >= 1_000 => {}
                _ => invalid_candidate = true,
            }
        }
    }
    (
        window_tokens,
        invalid_candidate.then(|| "WINDOW_INVALID".to_string()),
    )
}

fn usage_date(json: &Value) -> String {
    json.get("timestamp")
        .and_then(|value| value.as_str())
        .and_then(parse_local_date)
        .unwrap_or_else(|| Local::now().date_naive().format("%Y-%m-%d").to_string())
}

fn parse_timestamp_ms(timestamp: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn parse_local_date(timestamp: &str) -> Option<String> {
    DateTime::parse_from_rfc3339(timestamp).ok().map(|dt| {
        dt.with_timezone(&Local)
            .date_naive()
            .format("%Y-%m-%d")
            .to_string()
    })
}

fn number_field(value: &Value, names: &[&str]) -> u64 {
    names
        .iter()
        .find_map(|name| value.get(*name).and_then(|field| field.as_u64()))
        .unwrap_or(0)
}

fn strict_number_field(value: &Value, name: &str) -> Option<u64> {
    value.get(name)?.as_u64()
}

fn strict_optional_number_field(value: &Value, name: &str) -> Option<u64> {
    value.get(name).map_or(Some(0), |field| field.as_u64())
}

#[cfg(test)]
#[path = "claude_session_service_tests.rs"]
mod tests;
