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
mod tests {
    use super::{
        extract_session_description, number_field, parse_local_date, parse_session_file,
        read_latest_context_usage, read_session_usage, scan_session_usage,
    };
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use tempfile::NamedTempFile;

    fn write_session_file(lines: &[&str]) -> PathBuf {
        let temp_file = NamedTempFile::new().expect("temp file");
        let (_file, path) = temp_file.keep().expect("persist temp file");
        fs::write(&path, lines.join("\n")).expect("write session file");
        path
    }

    /// jsonl 追加写：usage 测试需要精确控制每行是否带结尾换行。
    fn write_raw_file(content: &str) -> PathBuf {
        let temp_file = NamedTempFile::new().expect("temp file");
        let (_file, path) = temp_file.keep().expect("persist temp file");
        fs::write(&path, content).expect("write raw file");
        path
    }

    fn usage_line(input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"2026-01-15T12:00:00Z","message":{{"usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
        )
    }

    #[test]
    fn scan_counts_only_real_user_prompts_and_tracks_model_and_span() {
        let path = write_raw_file(&[
            r#"{"type":"summary","summary":"no timestamp here"}"#,
            r#"{"type":"user","uuid":"u1","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"first prompt"}}"#,
            // 同一 uuid 重复写入只算一次
            r#"{"type":"user","uuid":"u1","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"first prompt"}}"#,
            r#"{"type":"assistant","timestamp":"2026-01-15T10:00:05Z","requestId":"r1","message":{"id":"m1","model":"claude-opus-4-5","usage":{"input_tokens":10,"output_tokens":5}}}"#,
            r#"{"type":"user","uuid":"u2","timestamp":"2026-01-15T10:00:06Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}"#,
            r#"{"type":"user","uuid":"u3","isMeta":true,"timestamp":"2026-01-15T10:00:07Z","message":{"role":"user","content":"<command-message>meta</command-message>"}}"#,
            r#"{"type":"user","uuid":"u4","timestamp":"2026-01-15T10:00:08Z","message":{"role":"user","content":"<local-command-stdout>done</local-command-stdout>"}}"#,
            r#"{"type":"user","uuid":"u5","timestamp":"2026-01-15T10:00:09Z","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
            r#"{"type":"user","uuid":"u6","timestamp":"2026-01-15T11:30:00Z","message":{"role":"user","content":[{"type":"text","text":"second prompt"}]}}"#,
            r#"{"type":"assistant","timestamp":"2026-01-15T11:30:05Z","requestId":"r2","message":{"id":"m2","model":"<synthetic>","usage":{"input_tokens":3,"output_tokens":0}}}"#,
        ]
        .map(|line| format!("{line}\n"))
        .concat());

        let scan = scan_session_usage(&path).expect("scan");
        assert_eq!(scan.turn_dates.len(), 2, "only u1 and u6 are user prompts");
        assert!(!scan.is_sidechain);
        assert_eq!(scan.entries.len(), 2);
        assert_eq!(scan.entries[0].model.as_deref(), Some("claude-opus-4-5"));
        assert_eq!(scan.entries[1].model, None, "<synthetic> is not a model");
        let span = scan.last_timestamp_ms.unwrap() - scan.first_timestamp_ms.unwrap();
        assert_eq!(span, (90 * 60 + 5) * 1000);
    }

    #[test]
    fn scan_marks_subagent_transcripts_as_sidechain() {
        let path = write_raw_file(concat!(
            r#"{"type":"user","isSidechain":true,"uuid":"a","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"agent task"}}"#,
            "\n"
        ));
        let scan = scan_session_usage(&path).expect("scan");
        assert!(scan.is_sidechain);
        assert!(scan.turn_dates.is_empty());

        // 旧版把 sidechain 行混写进主会话：仍是主会话，只是 sidechain 提问不计数
        let mixed = write_raw_file(concat!(
            r#"{"type":"user","uuid":"m","timestamp":"2026-01-15T09:00:00Z","message":{"role":"user","content":"main task"}}"#,
            "\n",
            r#"{"type":"user","isSidechain":true,"uuid":"a","timestamp":"2026-01-15T10:00:00Z","message":{"role":"user","content":"agent task"}}"#,
            "\n"
        ));
        let scan = scan_session_usage(&mixed).expect("scan");
        assert!(!scan.is_sidechain);
        assert_eq!(scan.turn_dates.len(), 1);
    }

    #[test]
    fn extract_description_reads_string_content() {
        let path = write_session_file(&[
            r#"{"type":"user","message":{"content":"fix the resume flow for claude sessions"}}"#,
        ]);

        assert_eq!(
            extract_session_description(&path),
            "fix the resume flow for claude sessions"
        );
    }

    #[test]
    fn extract_description_skips_interrupted_plan_and_short() {
        let path = write_session_file(&[
            r#"{"type":"user","message":{"content":"[Request interrupted by user]"}}"#,
            r#"{"type":"user","message":{"content":"Implement the following plan: do stuff"}}"#,
            r#"{"type":"user","message":{"content":"hi"}}"#,
            r#"{"type":"user","message":{"content":"real user question here"}}"#,
        ]);

        assert_eq!(
            extract_session_description(&path),
            "real user question here"
        );
    }

    #[test]
    fn extract_description_skips_progress_data_messages() {
        // 带 data 字段的是 agent 内部 progress 消息，不能当描述。
        let path = write_session_file(&[
            r#"{"type":"user","data":{"step":1},"message":{"content":"internal progress text"}}"#,
            r#"{"type":"assistant","message":{"content":"assistant reply ignored"}}"#,
            r#"{"type":"user","message":{"content":"actual first user message"}}"#,
        ]);

        assert_eq!(
            extract_session_description(&path),
            "actual first user message"
        );
    }

    #[test]
    fn extract_description_reads_array_content_skipping_tool_results() {
        let path = write_session_file(&[
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"tool output"},{"type":"text","text":"result for tool_use_id abc123"},{"type":"text","text":"describe the panes layout bug"}]}}"#,
        ]);

        assert_eq!(
            extract_session_description(&path),
            "describe the panes layout bug"
        );
    }

    #[test]
    fn extract_description_truncates_to_80_chars() {
        let long_text = "a".repeat(100);
        let line = format!(r#"{{"type":"user","message":{{"content":"{long_text}"}}}}"#);
        let path = write_session_file(&[&line]);

        let description = extract_session_description(&path);

        assert_eq!(description, format!("{}...", "a".repeat(80)));
    }

    #[test]
    fn extract_description_empty_when_no_user_message() {
        let path = write_session_file(&[
            r#"{"type":"assistant","message":{"content":"only assistant text"}}"#,
            "not valid json at all",
        ]);

        assert_eq!(extract_session_description(&path), "");
    }

    #[test]
    fn parse_session_file_uses_file_stem_as_id() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("session-abc-123.jsonl");
        fs::write(
            &path,
            r#"{"type":"user","message":{"content":"hello from parse test"}}"#,
        )
        .expect("write session file");

        let session = parse_session_file(&path, "D:/proj/app").expect("session");

        assert_eq!(session.id, "session-abc-123");
        assert_eq!(session.project_path, "D:/proj/app");
        assert_eq!(session.file_path, path.to_string_lossy());
        assert!(session.modified_at > 0);
        assert_eq!(session.description, "hello from parse test");
    }

    #[test]
    fn read_session_usage_extracts_claude_token_fields() {
        let line = r#"{"type":"assistant","timestamp":"2026-01-15T12:00:00Z","message":{"usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":30,"cache_creation_input_tokens":40}}}"#;
        let path = write_raw_file(&format!("{line}\n"));

        let (entries, offset) = read_session_usage(&path, 0).expect("usage");

        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.token_input, 10);
        assert_eq!(entry.token_output, 20);
        assert_eq!(entry.token_cache_read, 30);
        assert_eq!(entry.token_cache_creation, 40);
        // date 走本地时区转换，与实现同一条路径换算出期望值。
        let expected_date = parse_local_date("2026-01-15T12:00:00Z").expect("date");
        assert_eq!(entry.date, expected_date);
        assert_eq!(offset, (line.len() + 1) as u64);
    }

    #[test]
    fn latest_context_usage_keeps_only_the_last_assistant_observation() {
        let path = write_raw_file(concat!(
            r#"{"type":"assistant","message":{"model":"claude-haiku","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":2,"cache_creation_input_tokens":3}}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-sonnet","usage":{"input_tokens":20,"output_tokens":50,"cache_read_input_tokens":4,"cache_creation_input_tokens":6}}}"#,
            "\n",
        ));

        let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
        let observation = observation.expect("latest observation");
        assert_eq!(observation.usage.token_input, 20);
        assert_eq!(observation.usage.token_cache_read, 4);
        assert_eq!(observation.model.as_deref(), Some("claude-sonnet"));
    }

    #[test]
    fn latest_context_usage_reads_explicit_window_and_ignores_invalid_candidates() {
        let path = write_raw_file(concat!(
            r#"{"type":"assistant","message":{"model":"claude-sonnet","usage":{"input_tokens":20},"context_window_tokens":"200000"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"model":"claude-sonnet","usage":{"input_tokens":30},"max_context_tokens":1000000}}"#,
            "\n",
        ));

        let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
        let observation = observation.expect("latest observation");
        assert_eq!(observation.usage.token_input, 30);
        assert_eq!(observation.window_tokens, Some(1_000_000));

        let path = write_raw_file(
            r#"{"type":"assistant","message":{"usage":{"input_tokens":30,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"context_window":999}}
"#,
        );
        let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
        let observation = observation.expect("usage");
        assert_eq!(observation.window_tokens, None);
        assert_eq!(
            observation.window_diagnostic.as_deref(),
            Some("WINDOW_INVALID")
        );
    }

    #[test]
    fn latest_context_usage_preserves_a_real_zero_observation() {
        let path = write_raw_file(
            r#"{"type":"assistant","message":{"usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}
"#,
        );
        let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
        assert!(observation.is_some());
        assert_eq!(observation.expect("observation").usage.token_input, 0);
    }

    #[test]
    fn read_session_usage_filters_missing_or_empty_usage() {
        let content = concat!(
            r#"{"type":"user","message":{"content":"no usage field"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"usage":{"input_tokens":0,"output_tokens":0}}}"#,
            "\n",
            r#"{"type":"assistant","message":{"usage":{"input_tokens":5,"output_tokens":7}}}"#,
            "\n",
        );
        let path = write_raw_file(content);

        let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

        // 无 usage 的行与全零 usage（is_empty）都被过滤，只留最后一条。
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].token_input, 5);
        assert_eq!(entries[0].token_output, 7);
    }

    #[test]
    fn read_session_usage_dedups_repeated_message_id_last_wins() {
        // 同一条 assistant 消息按 content block 拆成多行（同 message.id + requestId、
        // 同 usage）——只计一次；渐进更新（同 key 不同 usage）取最后一行。
        let block = |output: u64| {
            format!(
                r#"{{"type":"assistant","requestId":"req-1","timestamp":"2026-01-15T12:00:00Z","message":{{"id":"msg-1","usage":{{"input_tokens":10,"output_tokens":{output},"cache_read_input_tokens":100,"cache_creation_input_tokens":0}}}}}}"#
            )
        };
        let other = r#"{"type":"assistant","requestId":"req-2","timestamp":"2026-01-15T12:00:00Z","message":{"id":"msg-2","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":4}}}"#;
        let content = format!("{}\n{}\n{}\n{other}\n", block(5), block(5), block(9));
        let path = write_raw_file(&content);

        let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

        assert_eq!(entries.len(), 2);
        // msg-1 三行只计一次，且取最后一行的 usage（output=9）
        assert_eq!(entries[0].token_input, 10);
        assert_eq!(entries[0].token_output, 9);
        assert_eq!(entries[0].token_cache_read, 100);
        assert_eq!(entries[1].token_input, 1);
    }

    #[test]
    fn read_session_usage_treats_different_request_ids_as_distinct() {
        // 同 message.id 不同 requestId（重试等场景）是两次真实计费，不去重。
        let line = |request_id: &str| {
            format!(
                r#"{{"type":"assistant","requestId":"{request_id}","timestamp":"2026-01-15T12:00:00Z","message":{{"id":"msg-1","usage":{{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}}}}"#
            )
        };
        let content = format!("{}\n{}\n", line("req-a"), line("req-b"));
        let path = write_raw_file(&content);

        let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn read_session_usage_keeps_lines_without_message_id() {
        // 无 message.id 的行（旧格式）无法去重，按原样逐行累加。
        let content = format!("{}\n{}\n", usage_line(3, 4), usage_line(3, 4));
        let path = write_raw_file(&content);

        let (entries, _offset) = read_session_usage(&path, 0).expect("usage");

        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn read_session_usage_skips_invalid_json_lines() {
        let content = format!("{{broken json\n{}\n", usage_line(3, 4));
        let path = write_raw_file(&content);

        let (entries, offset) = read_session_usage(&path, 0).expect("usage");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].token_input, 3);
        assert_eq!(offset, content.len() as u64);
    }

    #[test]
    fn read_session_usage_stops_before_trailing_partial_line() {
        // 最后一行没有 \n（写入中途），不能消费，offset 停在它之前。
        let complete = usage_line(1, 2);
        let content = format!("{complete}\n{{\"type\":\"assis");
        let path = write_raw_file(&content);

        let (entries, offset) = read_session_usage(&path, 0).expect("usage");

        assert_eq!(entries.len(), 1);
        assert_eq!(offset, (complete.len() + 1) as u64);
    }

    #[test]
    fn read_session_usage_resumes_from_offset() {
        let first = usage_line(1, 1);
        let path = write_raw_file(&format!("{first}\n"));
        let (_entries, offset) = read_session_usage(&path, 0).expect("first pass");

        // 模拟增量写入：追加一条新 usage 行后从上次 offset 续读。
        let second = usage_line(9, 9);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .expect("open for append");
        writeln!(file, "{second}").expect("append line");

        let (entries, new_offset) = read_session_usage(&path, offset).expect("second pass");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].token_input, 9);
        assert_eq!(new_offset, offset + (second.len() + 1) as u64);
    }

    #[test]
    fn read_session_usage_clamps_offset_beyond_len() {
        let content = format!("{}\n", usage_line(1, 2));
        let path = write_raw_file(&content);

        let (entries, offset) = read_session_usage(&path, 999_999).expect("usage");

        assert!(entries.is_empty());
        assert_eq!(offset, content.len() as u64);
    }

    #[test]
    fn number_field_fallback_and_parse_local_date() {
        let value = serde_json::json!({"prompt_tokens": 12});
        assert_eq!(number_field(&value, &["input_tokens", "prompt_tokens"]), 12);
        assert_eq!(number_field(&value, &["missing"]), 0);

        assert!(parse_local_date("not a timestamp").is_none());
        let date = parse_local_date("2026-01-15T12:00:00+08:00").expect("valid rfc3339");
        assert_eq!(date.len(), 10);
        assert_eq!(&date[4..5], "-");
        assert_eq!(&date[7..8], "-");
    }

    mod multi_root {
        use super::super::{list_all_sessions_in, list_sessions_in};
        use crate::services::login_account::SessionScanRoot;
        use crate::utils::claude_path::encode_claude_project_path;
        use std::fs;
        use std::path::Path;

        fn root(dir: &Path, account: Option<&str>) -> SessionScanRoot {
            SessionScanRoot {
                dir: dir.to_path_buf(),
                account_id: account.map(|a| format!("id-{a}")),
                account_name: account.map(str::to_string),
            }
        }

        fn write_session(projects: &Path, project_dir: &str, id: &str, text: &str) {
            let dir = projects.join(project_dir);
            fs::create_dir_all(&dir).unwrap();
            let line = format!(r#"{{"type":"user","message":{{"content":"{text}"}}}}"#);
            fs::write(dir.join(format!("{id}.jsonl")), line).unwrap();
        }

        #[test]
        fn lists_sessions_from_default_and_account_roots_with_account_tag() {
            let default = tempfile::tempdir().unwrap();
            let account = tempfile::tempdir().unwrap();
            let project = "/work/demo";
            let encoded = encode_claude_project_path(project);
            write_session(default.path(), &encoded, "s-default", "hello from default");
            write_session(account.path(), &encoded, "s-account", "hello from account");
            write_session(
                account.path(),
                "other-project",
                "s-other",
                "unrelated session",
            );
            let roots = [
                root(default.path(), None),
                root(account.path(), Some("Work")),
            ];

            let sessions = list_sessions_in(&roots, project, 10).unwrap();
            let mut ids: Vec<_> = sessions.iter().map(|s| s.id.as_str()).collect();
            ids.sort();
            assert_eq!(ids, ["s-account", "s-default"]);
            let tagged = sessions.iter().find(|s| s.id == "s-account").unwrap();
            assert_eq!(tagged.account_name.as_deref(), Some("Work"));
            assert_eq!(tagged.account_id.as_deref(), Some("id-Work"));
            let untagged = sessions.iter().find(|s| s.id == "s-default").unwrap();
            assert!(untagged.account_name.is_none());

            let all = list_all_sessions_in(&roots, 10).unwrap();
            assert_eq!(all.len(), 3);
        }

        #[test]
        fn dedupes_by_session_id_and_skips_missing_roots() {
            let default = tempfile::tempdir().unwrap();
            let account = tempfile::tempdir().unwrap();
            write_session(default.path(), "p", "same-id", "first copy here");
            write_session(account.path(), "p", "same-id", "second copy here");
            let missing = default.path().join("does-not-exist");
            let roots = [
                root(default.path(), None),
                root(account.path(), Some("Work")),
                root(&missing, Some("Gone")),
            ];
            let all = list_all_sessions_in(&roots, 10).unwrap();
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].id, "same-id");
        }
    }
}
