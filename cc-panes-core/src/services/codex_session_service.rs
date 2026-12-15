//! Codex Session Service — 从 ~/.codex/sessions 读取 Codex CLI 历史会话
//!
//! 提供按项目或全局列举 Codex 会话的能力，并支持从会话文件中提取基本元数据。

use crate::models::{SessionUsageScan, UsageEntry};
use crate::services::login_account::{session_scan_roots, SessionScanRoot};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tracing::warn;

#[cfg(windows)]
use crate::utils::no_window_command;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CodexSession {
    pub id: String,
    pub project_path: String,
    pub modified_at: u64,
    pub file_path: String,
    pub description: String,
    /// 会话所在的登录账号（默认目录里的会话为空）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LatestContextUsage {
    pub usage: UsageEntry,
    pub model: Option<String>,
    pub window_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub window_diagnostic: Option<String>,
}

struct ParsedContextUsage {
    usage: UsageEntry,
    window_tokens: Option<u64>,
    total_tokens: Option<u64>,
    window_diagnostic: Option<String>,
}

const MAX_CONTEXT_USAGE_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CONTEXT_USAGE_LINE_BYTES: usize = 1024 * 1024;
const MAX_CONTEXT_USAGE_LINES: usize = 20_000;

/// WSL 视角的会话路径比较键（实现见 `cc_panes_paths::wsl_compare_key`）：盘符 / WSL UNC /
/// `\\?\` 扩展前缀统一到 WSL 内看到的 POSIX `/mnt/<drive>/...`，`/mnt/<x>/` 开头的整体小写，
/// WSL Linux 路径保持大小写。让 Windows/UNC 形态的候选能匹配 rollout 里 POSIX 形态的
/// `session_meta.cwd`。键不含 distro，跨发行版的区分由调用方负责。
pub(crate) fn normalize_cross_platform_compare_path(path: &str) -> String {
    cc_panes_paths::wsl_compare_key(path)
}

fn collect_user_text(content: &Value) -> Option<String> {
    let items = content.as_array()?;
    let mut merged = Vec::new();
    for item in items {
        if item.get("type").and_then(|value| value.as_str()) != Some("input_text") {
            continue;
        }
        let text = item
            .get("text")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())?;
        merged.push(text.to_string());
    }
    if merged.is_empty() {
        None
    } else {
        Some(merged.join("\n"))
    }
}

fn should_skip_description(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.len() < 3
        || trimmed == "继续"
        || trimmed.eq_ignore_ascii_case("continue")
        || trimmed.starts_with("# AGENTS.md instructions")
        || trimmed.contains("<environment_context>")
}

fn truncate_description(text: &str) -> String {
    let desc: String = text.chars().take(80).collect();
    if desc.len() < text.len() {
        format!("{}...", desc)
    } else {
        desc
    }
}

fn extract_session_description(file_path: &Path) -> String {
    let file = match File::open(file_path) {
        Ok(file) => file,
        Err(_) => return String::new(),
    };
    let reader = BufReader::new(file);

    for line in reader.lines().take(200) {
        let line = match line {
            Ok(line) => line,
            Err(_) => continue,
        };
        let json: Value = match serde_json::from_str(&line) {
            Ok(json) => json,
            Err(_) => continue,
        };
        if json.get("type").and_then(|value| value.as_str()) != Some("response_item") {
            continue;
        }
        let payload = match json.get("payload") {
            Some(payload) => payload,
            None => continue,
        };
        if payload.get("type").and_then(|value| value.as_str()) != Some("message") {
            continue;
        }
        if payload.get("role").and_then(|value| value.as_str()) != Some("user") {
            continue;
        }
        let text = match payload.get("content").and_then(collect_user_text) {
            Some(text) => text,
            None => continue,
        };
        if should_skip_description(&text) {
            continue;
        }
        return truncate_description(&text);
    }

    String::new()
}

pub fn read_session_meta(file_path: &Path) -> Option<(String, String)> {
    let file = File::open(file_path).ok()?;
    let reader = BufReader::new(file);

    for line in reader.lines().take(20) {
        let line = line.ok()?;
        let json: Value = serde_json::from_str(&line).ok()?;
        if json.get("type").and_then(|value| value.as_str()) != Some("session_meta") {
            continue;
        }
        let payload = json.get("payload")?;
        let id = payload.get("id")?.as_str()?.to_string();
        let cwd = payload.get("cwd")?.as_str()?.to_string();
        return Some((id, cwd));
    }

    None
}

fn parse_session_file(file_path: &Path) -> Option<CodexSession> {
    let (id, cwd) = read_session_meta(file_path)?;
    let metadata = fs::metadata(file_path).ok()?;
    let modified = metadata.modified().ok()?;
    let modified_at = modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_secs();

    Some(CodexSession {
        id,
        project_path: cwd,
        modified_at,
        file_path: file_path.to_string_lossy().to_string(),
        description: extract_session_description(file_path),
        account_id: None,
        account_name: None,
    })
}

fn collect_session_files(root: &Path, sessions: &mut Vec<CodexSession>) -> Result<(), String> {
    let entries = fs::read_dir(root).map_err(|error| error.to_string())?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_session_files(&path, sessions)?;
            continue;
        }
        if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
            continue;
        }
        if let Some(session) = parse_session_file(&path) {
            sessions.push(session);
        }
    }
    Ok(())
}

fn filter_sessions(
    sessions: Vec<CodexSession>,
    project_path: &str,
    limit: usize,
) -> Vec<CodexSession> {
    let target = normalize_cross_platform_compare_path(project_path);
    let mut filtered = sessions
        .into_iter()
        .filter(|session| normalize_cross_platform_compare_path(&session.project_path) == target)
        .collect::<Vec<_>>();
    filtered.truncate(limit);
    filtered
}

pub fn list_sessions(project_path: &str, limit: usize) -> Result<Vec<CodexSession>, String> {
    Ok(filter_sessions(
        list_all_sessions(limit.saturating_mul(4).max(limit))?,
        project_path,
        limit,
    ))
}

/// 默认 `sessions` 目录（`CODEX_HOME` 或 `~/.codex`）+ 各登录账号目录下的 `sessions`。
pub fn codex_sessions_roots() -> Vec<SessionScanRoot> {
    session_scan_roots("codex", codex_sessions_root().ok())
}

pub fn list_all_sessions(limit: usize) -> Result<Vec<CodexSession>, String> {
    let default_root = codex_sessions_root().ok();
    list_all_sessions_in(&session_scan_roots("codex", default_root), limit)
}

/// 在给定的若干 `sessions` 根下列出全部会话：各账号的条目带归属，同一会话 id 只留最新一条。
/// 不存在的根跳过。
pub fn list_all_sessions_in(
    roots: &[SessionScanRoot],
    limit: usize,
) -> Result<Vec<CodexSession>, String> {
    let mut sessions = Vec::new();
    for root in roots {
        if !root.dir.is_dir() {
            continue;
        }
        let start = sessions.len();
        collect_session_files(&root.dir, &mut sessions)?;
        for session in &mut sessions[start..] {
            session.account_id = root.account_id.clone();
            session.account_name = root.account_name.clone();
        }
    }
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_at));
    let mut seen = std::collections::HashSet::new();
    sessions.retain(|session| seen.insert(session.id.clone()));
    sessions.truncate(limit);
    Ok(sessions)
}

fn codex_sessions_root() -> Result<PathBuf, String> {
    if let Some(codex_home) = std::env::var_os("CODEX_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(codex_home).join("sessions"));
    }
    let home = dirs::home_dir().ok_or_else(|| "Failed to get user home directory".to_string())?;
    Ok(home.join(".codex").join("sessions"))
}

pub fn read_session_usage(
    jsonl_path: &Path,
    from_byte_offset: u64,
) -> Result<(Vec<UsageEntry>, u64), String> {
    scan_session_from(jsonl_path, from_byte_offset).map(|(scan, offset)| (scan.entries, offset))
}

/// 完整扫描一份 Codex rollout：用量（带当时生效的模型）+ 用户提问 + 时间跨度。
pub fn scan_session_usage(jsonl_path: &Path) -> Result<SessionUsageScan, String> {
    scan_session_from(jsonl_path, 0).map(|(scan, _)| scan)
}

fn scan_session_from(
    jsonl_path: &Path,
    from_byte_offset: u64,
) -> Result<(SessionUsageScan, u64), String> {
    let mut file = File::open(jsonl_path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let start = from_byte_offset.min(len);
    file.seek(SeekFrom::Start(start))
        .map_err(|e| e.to_string())?;

    let mut reader = BufReader::new(file);
    let mut offset = start;
    let mut scan = SessionUsageScan::default();
    // token_count 事件不带模型；模型来自之前的 turn_context / session_meta 行。
    let mut current_model: Option<String> = None;

    loop {
        let mut buf = Vec::new();
        let read = reader
            .read_until(b'\n', &mut buf)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        if !buf.ends_with(b"\n") {
            break;
        }
        let line_offset = offset;
        offset += read as u64;

        let line = String::from_utf8_lossy(&buf);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        match serde_json::from_str::<Value>(trimmed) {
            Ok(json) => {
                if let Some(model) = codex_model(&json).filter(|model| !model.is_empty()) {
                    current_model = Some(model);
                }
                if let Some(ms) = json
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                    .map(|dt| dt.timestamp_millis())
                {
                    scan.observe_timestamp(ms);
                }
                if is_codex_user_prompt(&json) {
                    scan.turn_dates.push(usage_date(&json));
                }
                if let Some(mut entry) =
                    extract_codex_usage(&json).filter(|entry| !entry.is_empty())
                {
                    if entry.model.is_none() {
                        entry.model = current_model.clone();
                    }
                    scan.entries.push(entry);
                }
            }
            Err(error) => {
                warn!(
                    path = %jsonl_path.display(),
                    offset = line_offset,
                    err = %error,
                    "Skipping invalid Codex jsonl line"
                );
            }
        }
    }

    Ok((scan, offset))
}

/// 用户提问：`event_msg` / `user_message`（Codex 只在真人输入时写这一条）。
fn is_codex_user_prompt(json: &Value) -> bool {
    json.get("type").and_then(Value::as_str) == Some("event_msg")
        && json.pointer("/payload/type").and_then(Value::as_str) == Some("user_message")
}

/// Read the latest token_count observation, including the context window when present.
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
    let mut model: Option<String> = None;
    let mut latest: Option<LatestContextUsage> = None;
    let mut offset = start;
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
        if let Some(found_model) = codex_model(&json) {
            model = Some(found_model);
        }
        let Some(observation) = extract_codex_context_usage(&json) else {
            continue;
        };
        latest = Some(LatestContextUsage {
            usage: observation.usage,
            model: model.clone(),
            window_tokens: observation.window_tokens,
            total_tokens: observation.total_tokens,
            window_diagnostic: observation.window_diagnostic,
        });
    }

    Ok((latest, offset))
}

fn extract_codex_context_usage(json: &Value) -> Option<ParsedContextUsage> {
    let is_token_count = json.get("type").and_then(Value::as_str) == Some("event_msg")
        && json.pointer("/payload/type").and_then(Value::as_str) == Some("token_count");
    if is_token_count {
        let usage = json.pointer("/payload/info/last_token_usage")?;
        let input = strict_context_number_field(usage, &["input_tokens", "prompt_tokens"])?;
        let output = strict_context_number_field(usage, &["output_tokens", "completion_tokens"])?;
        let total = strict_context_number_field(usage, &["total_tokens"])?.or_else(|| {
            input
                .zip(output)
                .map(|(input, output)| input.saturating_add(output))
        });
        let (window_tokens, window_diagnostic) =
            context_window_candidate(json.pointer("/payload/info/model_context_window"));
        return Some(ParsedContextUsage {
            usage: UsageEntry {
                date: usage_date(json),
                token_input: input.unwrap_or(0),
                token_output: output.unwrap_or(0),
                token_cache_read: cache_read_tokens(usage),
                token_cache_creation: number_field(usage, &["cache_creation_input_tokens"]),
                model: None,
            },
            window_tokens,
            total_tokens: total,
            window_diagnostic,
        });
    }

    if json.get("type").and_then(Value::as_str) != Some("response_item") {
        return None;
    }
    let payload = json.get("payload")?;
    let usage = payload
        .get("usage")
        .or_else(|| {
            payload
                .get("response")
                .and_then(|response| response.get("usage"))
        })
        .or_else(|| payload.get("payload").and_then(|inner| inner.get("usage")))?;
    let input = strict_context_number_field(usage, &["input_tokens", "prompt_tokens"])?;
    let output = strict_context_number_field(usage, &["output_tokens", "completion_tokens"])?;
    let total = input
        .zip(output)
        .map(|(input, output)| input.saturating_add(output));
    let (window_tokens, window_diagnostic) =
        context_window_candidate(payload.get("model_context_window"));
    Some(ParsedContextUsage {
        usage: UsageEntry {
            date: usage_date(json),
            token_input: input.unwrap_or(0),
            token_output: output.unwrap_or(0),
            token_cache_read: cache_read_tokens(usage),
            token_cache_creation: number_field(usage, &["cache_creation_input_tokens"]),
            model: None,
        },
        window_tokens,
        total_tokens: total,
        window_diagnostic,
    })
}

fn context_window_candidate(candidate: Option<&Value>) -> (Option<u64>, Option<String>) {
    match candidate {
        None => (None, None),
        Some(value) => match value.as_u64() {
            Some(window) if window >= 1_000 => (Some(window), None),
            _ => (None, Some("WINDOW_INVALID".to_string())),
        },
    }
}

pub(crate) fn codex_model(json: &Value) -> Option<String> {
    [
        "/payload/info/model",
        "/payload/model",
        "/payload/turn_context/model",
        "/payload/session_meta/model",
    ]
    .iter()
    .find_map(|pointer| json.pointer(pointer).and_then(Value::as_str))
    .map(str::to_string)
}

fn extract_codex_usage(json: &Value) -> Option<UsageEntry> {
    if json.get("type").and_then(|value| value.as_str()) == Some("event_msg")
        && json
            .get("payload")
            .and_then(|payload| payload.get("type"))
            .and_then(|value| value.as_str())
            == Some("token_count")
    {
        let usage = json.get("payload")?.get("info")?.get("last_token_usage")?;
        return Some(UsageEntry {
            date: usage_date(json),
            token_input: fresh_input_tokens(usage),
            token_output: number_field(usage, &["output_tokens", "completion_tokens"]),
            // OpenAI Responses API: cached tokens 在 input_tokens_details.cached_tokens 嵌套
            // 顶层字段是历史/其他变体的兼容
            token_cache_read: cache_read_tokens(usage),
            token_cache_creation: number_field(usage, &["cache_creation_input_tokens"]),
            model: None,
        });
    }

    if json.get("type").and_then(|value| value.as_str()) != Some("response_item") {
        return None;
    }

    let payload = json.get("payload")?;
    let usage = payload
        .get("usage")
        .or_else(|| {
            payload
                .get("response")
                .and_then(|response| response.get("usage"))
        })
        .or_else(|| payload.get("payload").and_then(|inner| inner.get("usage")))?;

    Some(UsageEntry {
        date: usage_date(json),
        token_input: fresh_input_tokens(usage),
        token_output: number_field(usage, &["output_tokens", "completion_tokens"]),
        token_cache_read: cache_read_tokens(usage),
        token_cache_creation: number_field(usage, &["cache_creation_input_tokens"]),
        model: payload
            .get("model")
            .or_else(|| payload.pointer("/response/model"))
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn usage_date(json: &Value) -> String {
    json.get("timestamp")
        .and_then(|value| value.as_str())
        .or_else(|| {
            json.get("payload")
                .and_then(|payload| payload.get("timestamp"))
                .and_then(|value| value.as_str())
        })
        .and_then(parse_local_date)
        .unwrap_or_else(|| Local::now().date_naive().format("%Y-%m-%d").to_string())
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

/// Returns `Some(None)` for an absent field and `None` for a schema/type error.
fn strict_context_number_field(value: &Value, names: &[&str]) -> Option<Option<u64>> {
    for name in names {
        if let Some(field) = value.get(*name) {
            return field.as_u64().map(Some);
        }
    }
    Some(None)
}

fn cache_read_tokens(usage: &Value) -> u64 {
    number_field(usage, &["cache_read_input_tokens", "cached_input_tokens"])
        .max(
            usage
                .get("input_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
        )
        .max(
            usage
                .get("prompt_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
                .and_then(|value| value.as_u64())
                .unwrap_or(0),
        )
}

/// OpenAI reports cached input as a subset of input tokens. Store the fresh
/// input portion so every CLI shares the same aggregate token semantics.
fn fresh_input_tokens(usage: &Value) -> u64 {
    number_field(usage, &["input_tokens", "prompt_tokens"]).saturating_sub(cache_read_tokens(usage))
}

#[cfg(windows)]
fn parse_serialized_sessions(stdout: &str) -> Result<Vec<CodexSession>, String> {
    let mut sessions = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let session: CodexSession = serde_json::from_str(trimmed)
            .map_err(|error| format!("Failed to parse WSL Codex session payload: {}", error))?;
        sessions.push(session);
    }
    Ok(sessions)
}

#[cfg(windows)]
fn resolve_wsl_distro(distro: Option<&str>) -> Result<String, String> {
    if let Some(distro) = distro.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(distro.to_string());
    }

    crate::services::wsl_discovery_service::resolve_default_distro()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "No default WSL distro found".to_string())
}

#[cfg(windows)]
fn collect_wsl_sessions(limit: usize, distro: Option<&str>) -> Result<Vec<CodexSession>, String> {
    let distro = resolve_wsl_distro(distro)?;
    let wsl_path = which::which("wsl.exe")
        .or_else(|_| which::which("wsl"))
        .map_err(|_| "wsl.exe not found in PATH".to_string())?;

    let script = format!(
        r###"PY_BIN=""
if command -v python3 >/dev/null 2>&1; then
  PY_BIN="$(command -v python3)"
elif command -v python >/dev/null 2>&1; then
  PY_BIN="$(command -v python)"
else
  exit 127
fi
"\$PY_BIN" - <<'PY'
import json
import os
from pathlib import Path

LIMIT = {limit}
ROOT = (Path(os.environ["CODEX_HOME"]) if os.environ.get("CODEX_HOME") else Path.home() / ".codex") / "sessions"

def should_skip(text: str) -> bool:
    trimmed = text.strip()
    return (
        len(trimmed) < 3
        or trimmed == "继续"
        or trimmed.lower() == "continue"
        or trimmed.startswith("# AGENTS.md instructions")
        or "<environment_context>" in trimmed
    )

def truncate(text: str) -> str:
    return text[:80] + ("..." if len(text) > 80 else "")

def extract_desc(path: Path) -> str:
    try:
        with path.open("r", encoding="utf-8", errors="replace") as handle:
            for idx, line in enumerate(handle):
                if idx >= 200:
                    break
                try:
                    payload = json.loads(line)
                except Exception:
                    continue
                if payload.get("type") != "response_item":
                    continue
                body = payload.get("payload") or {{}}
                if body.get("type") != "message" or body.get("role") != "user":
                    continue
                items = body.get("content") or []
                texts = []
                for item in items:
                    if item.get("type") != "input_text":
                        continue
                    text = (item.get("text") or "").strip()
                    if not text or should_skip(text):
                        continue
                    texts.append(text)
                if texts:
                    return truncate("\\n".join(texts))
    except OSError:
        return ""
    return ""

def parse_meta(path: Path):
    try:
        with path.open("r", encoding="utf-8", errors="replace") as handle:
            for idx, line in enumerate(handle):
                if idx >= 20:
                    break
                try:
                    payload = json.loads(line)
                except Exception:
                    continue
                if payload.get("type") != "session_meta":
                    continue
                meta = payload.get("payload") or {{}}
                session_id = meta.get("id")
                cwd = meta.get("cwd")
                if session_id and cwd:
                    return session_id, cwd
    except OSError:
        return None, None
    return None, None

sessions = []
if ROOT.exists():
    for path in ROOT.rglob("*.jsonl"):
        session_id, cwd = parse_meta(path)
        if not session_id or not cwd:
            continue
        try:
            modified_at = int(path.stat().st_mtime)
        except OSError:
            continue
        sessions.append({{
            "id": session_id,
            "project_path": cwd,
            "modified_at": modified_at,
            "file_path": str(path),
            "description": extract_desc(path),
        }})

sessions.sort(key=lambda item: item["modified_at"], reverse=True)
for session in sessions[:LIMIT]:
    print(json.dumps(session, ensure_ascii=False))
PY"###,
        limit = limit,
    );

    let output = no_window_command(&wsl_path)
        .args(["-d", &distro, "--", "bash", "-lc", &script])
        .output()
        .map_err(|error| format!("Failed to run WSL Codex session scan: {}", error))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("WSL Codex session scan failed: {}", stderr.trim()));
    }

    parse_serialized_sessions(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(not(windows))]
fn collect_wsl_sessions(_limit: usize, _distro: Option<&str>) -> Result<Vec<CodexSession>, String> {
    Err("WSL Codex session extraction is only supported on Windows hosts".to_string())
}

pub fn list_wsl_sessions(
    project_path: &str,
    limit: usize,
    distro: Option<&str>,
) -> Result<Vec<CodexSession>, String> {
    Ok(filter_sessions(
        collect_wsl_sessions(limit.saturating_mul(4).max(limit), distro)?,
        project_path,
        limit,
    ))
}

pub fn list_all_wsl_sessions(
    limit: usize,
    distro: Option<&str>,
) -> Result<Vec<CodexSession>, String> {
    collect_wsl_sessions(limit, distro)
}

/// Resolve an optional legacy backfill using the same candidate order in both hosts.
pub fn detect_launch_session(
    project_path: &str,
    workspace_path: Option<&str>,
    runtime_kind: &str,
    wsl_distro: Option<&str>,
    after_ts: &str,
) -> Result<Option<String>, String> {
    let after = chrono::DateTime::parse_from_rfc3339(after_ts)
        .map_err(|e| format!("Invalid timestamp: {e}"))?
        .with_timezone(&chrono::Utc);
    let candidates = workspace_path
        .into_iter()
        .chain([project_path])
        .collect::<Vec<_>>();
    if runtime_kind == "wsl" {
        detect_wsl_session(&candidates, after, wsl_distro)
    } else {
        detect_session(&candidates, after)
    }
}

pub fn detect_session(
    cli_project_paths: &[&str],
    after: chrono::DateTime<chrono::Utc>,
) -> Result<Option<String>, String> {
    let max_scan = 500usize;
    let sessions = list_all_sessions(max_scan)?;
    detect_in_sessions(sessions, cli_project_paths, after)
}

fn detect_in_sessions(
    sessions: Vec<CodexSession>,
    cli_project_paths: &[&str],
    after: chrono::DateTime<chrono::Utc>,
) -> Result<Option<String>, String> {
    let targets = cli_project_paths
        .iter()
        .map(|path| normalize_cross_platform_compare_path(path))
        .collect::<Vec<_>>();

    // mtime 被截成整秒（CodexSession.modified_at = as_secs），而 after 带亚秒；
    // 同秒生成的 rollout 会出现 modified_at < after。放宽 1s 容差以免误跳。
    // after 取 spawn 时刻，旧会话 mtime 远早于它，1s 容差不会误纳旧会话。
    let after_relaxed = after - chrono::Duration::seconds(1);

    // 按 mtime 倒序，确保同 cwd 多个候选时取最新（并发/重启场景）。
    let mut sessions = sessions;
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_at));

    for session in sessions {
        let modified_at =
            chrono::DateTime::<chrono::Utc>::from_timestamp(session.modified_at as i64, 0)
                .ok_or_else(|| "Invalid Codex session timestamp".to_string())?;
        if modified_at < after_relaxed {
            continue;
        }
        let session_path = normalize_cross_platform_compare_path(&session.project_path);
        if targets.contains(&session_path) {
            return Ok(Some(session.id));
        }
    }

    Ok(None)
}

pub fn detect_wsl_session(
    cli_project_paths: &[&str],
    after: chrono::DateTime<chrono::Utc>,
    distro: Option<&str>,
) -> Result<Option<String>, String> {
    let max_scan = 500usize;
    let sessions = list_all_wsl_sessions(max_scan, distro)?;
    detect_in_sessions(sessions, cli_project_paths, after)
}

#[cfg(test)]
mod tests {
    use super::{
        detect_in_sessions, extract_session_description, filter_sessions,
        normalize_cross_platform_compare_path, parse_session_file, read_latest_context_usage,
        scan_session_usage, CodexSession,
    };
    use std::fs;
    use tempfile::NamedTempFile;

    fn write_session_file(lines: &[&str]) -> std::path::PathBuf {
        let temp_file = NamedTempFile::new().expect("temp file");
        let (_file, path) = temp_file.keep().expect("persist temp file");
        fs::write(&path, lines.join("\n")).expect("write session file");
        path
    }

    #[test]
    fn scan_attributes_token_counts_to_the_active_model_and_counts_user_messages() {
        let path = write_session_file(&[
            r#"{"timestamp":"2026-01-15T10:00:00Z","type":"session_meta","payload":{"id":"s"}}"#,
            r#"{"timestamp":"2026-01-15T10:00:01Z","type":"turn_context","payload":{"model":"gpt-5.5-codex"}}"#,
            r#"{"timestamp":"2026-01-15T10:00:02Z","type":"event_msg","payload":{"type":"user_message","message":"do it"}}"#,
            r#"{"timestamp":"2026-01-15T10:00:03Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>"}]}}"#,
            r#"{"timestamp":"2026-01-15T10:00:04Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":100,"output_tokens":10}}}}"#,
            r#"{"timestamp":"2026-01-15T12:00:00Z","type":"turn_context","payload":{"model":"gpt-6.2-astra"}}"#,
            r#"{"timestamp":"2026-01-15T12:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"again"}}"#,
            r#"{"timestamp":"2026-01-15T12:00:02Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":50,"output_tokens":5}}}}"#,
            "",
        ]);

        let scan = scan_session_usage(&path).expect("scan");
        let models: Vec<_> = scan
            .entries
            .iter()
            .map(|entry| entry.model.as_deref())
            .collect();
        assert_eq!(models, [Some("gpt-5.5-codex"), Some("gpt-6.2-astra")]);
        assert_eq!(scan.turn_dates.len(), 2);
        let span = scan.last_timestamp_ms.unwrap() - scan.first_timestamp_ms.unwrap();
        assert_eq!(span, 2 * 3600 * 1000 + 2000);
    }

    #[test]
    fn extract_session_description_skips_context_payloads() {
        let path = write_session_file(&[
            r#"{"type":"session_meta","payload":{"id":"session-1","cwd":"/tmp/project"}}"#,
            r##"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /tmp/project"}]}}"##,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the failing codex resume flow"}]}}"#,
        ]);

        let description = extract_session_description(&path);

        assert_eq!(description, "fix the failing codex resume flow");
    }

    #[test]
    fn latest_context_usage_reads_total_and_context_window() {
        let path = write_session_file(&[
            r#"{"type":"session_meta","payload":{"id":"codex-1","cwd":"/tmp/project","model":"gpt-5.6-sol"}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":139000,"input_tokens":100000,"output_tokens":39000},"model_context_window":353000}}}"#,
            "",
        ]);

        let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
        let observation = observation.expect("latest observation");
        assert_eq!(observation.total_tokens, Some(139_000));
        assert_eq!(observation.window_tokens, Some(353_000));
        assert_eq!(observation.model.as_deref(), Some("gpt-5.6-sol"));
    }

    #[test]
    fn latest_context_usage_reports_an_invalid_window_candidate() {
        let path = write_session_file(&[
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":1000,"input_tokens":900,"output_tokens":100},"model_context_window":"353000"}}}"#,
            "",
        ]);

        let (observation, _offset) = read_latest_context_usage(&path, 0).expect("context usage");
        let observation = observation.expect("latest observation");
        assert_eq!(observation.window_tokens, None);
        assert_eq!(
            observation.window_diagnostic.as_deref(),
            Some("WINDOW_INVALID")
        );
    }

    #[test]
    fn parse_session_file_reads_meta_fields() {
        let path = write_session_file(&[
            r#"{"type":"session_meta","payload":{"id":"session-42","cwd":"/tmp/project"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"continue"}]}}"#,
        ]);

        let session = parse_session_file(&path).expect("session metadata");

        assert_eq!(session.id, "session-42");
        assert_eq!(session.project_path, "/tmp/project");
        assert_eq!(session.file_path, path.to_string_lossy());
    }

    fn mk_session(id: &str, cwd: &str, modified_at: u64) -> CodexSession {
        CodexSession {
            id: id.to_string(),
            project_path: cwd.to_string(),
            modified_at,
            file_path: format!("/fake/{id}.jsonl"),
            description: String::new(),
            account_id: None,
            account_name: None,
        }
    }

    // after 对应的整秒时间戳：用一个固定基准便于构造 mtime。
    fn after_at(secs: u64) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::<chrono::Utc>::from_timestamp(secs as i64, 0).unwrap()
    }

    #[test]
    fn detect_matches_cwd_within_window() {
        let sessions = vec![
            mk_session("other", "/tmp/elsewhere", 1000),
            mk_session("hit", "/tmp/project", 1000),
        ];
        let got = detect_in_sessions(sessions, &["/tmp/project"], after_at(1000)).unwrap();
        assert_eq!(got, Some("hit".to_string()));
    }

    #[test]
    fn detect_skips_rollout_before_after_minus_epsilon() {
        // mtime=997, after=1000 → 比 after-1s(=999) 还早，跳过。
        let sessions = vec![mk_session("old", "/tmp/project", 997)];
        let got = detect_in_sessions(sessions, &["/tmp/project"], after_at(1000)).unwrap();
        assert_eq!(got, None);
    }

    #[test]
    fn detect_epsilon_tolerates_same_second_truncation() {
        // rollout 与 spawn 同秒：mtime 被截成 1000，after 实际带亚秒(用 1000 + 1ms 模拟)。
        // 没有 ε 时 1000 < 1000.001 会误跳；ε=1s 后 after_relaxed=999.001，命中。
        let after = chrono::DateTime::<chrono::Utc>::from_timestamp(1000, 1_000_000).unwrap();
        let sessions = vec![mk_session("samesec", "/tmp/project", 1000)];
        let got = detect_in_sessions(sessions, &["/tmp/project"], after).unwrap();
        assert_eq!(got, Some("samesec".to_string()));
    }

    #[test]
    fn detect_picks_latest_when_multiple_same_cwd() {
        // 并发同 cwd：乱序给入，应取 mtime 最新的。
        let sessions = vec![
            mk_session("older", "/tmp/project", 1000),
            mk_session("newest", "/tmp/project", 1005),
            mk_session("mid", "/tmp/project", 1002),
        ];
        let got = detect_in_sessions(sessions, &["/tmp/project"], after_at(1000)).unwrap();
        assert_eq!(got, Some("newest".to_string()));
    }

    #[test]
    fn detect_normalizes_windows_path_case_and_backslash() {
        // candidate 用 Windows 反斜杠+大写，rollout cwd 用小写正斜杠，应命中。
        let sessions = vec![mk_session("win", "d:/proj/app", 1000)];
        let got = detect_in_sessions(sessions, &["D:\\Proj\\App"], after_at(1000)).unwrap();
        assert_eq!(got, Some("win".to_string()));
    }

    #[test]
    fn normalize_cross_platform_compare_path_cases() {
        let cases = [
            // 盘符 → /mnt/<x>，整体小写
            ("I:\\Proj", "/mnt/i/proj"),
            ("D:/Code/App", "/mnt/d/code/app"),
            // WSL UNC 各变体
            (r"\\wsl.localhost\Ubuntu\mnt\d\cc-book", "/mnt/d/cc-book"),
            (r"\\wsl$\Ubuntu\mnt\i\x", "/mnt/i/x"),
            // 兼容 \\wsl\<distro> 历史写法。
            (r"\\wsl\Ubuntu\mnt\d\x", "/mnt/d/x"),
            // \\?\D:\x 与 \\?\UNC\wsl.localhost\... 扩展前缀须先剥离再归一。
            (r"\\?\D:\x", "/mnt/d/x"),
            (r"\\?\UNC\wsl.localhost\Ubuntu\mnt\d\x", "/mnt/d/x"),
            // POSIX 透传
            ("/mnt/i/x", "/mnt/i/x"),
            // POSIX 大小写敏感，不 lowercase；去尾斜杠。
            ("/home/dev/Repo/", "/home/dev/Repo"),
            // 纯网络共享不转 /mnt，仅保守归一（lowercase + 去尾斜杠）。
            (r"\\server\share\X", "//server/share/x"),
            // C:relative（: 后非分隔符）不当绝对盘符，仅兜底归一。
            ("C:relative", "c:relative"),
            (r"\\wsl.localhost\Ubuntu\mnt\d\foo", "/mnt/d/foo"),
            // 路径中部的 /mnt/ 不是挂载盘，保持大小写。
            ("/home/u/mnt/a/Foo", "/home/u/mnt/a/Foo"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                normalize_cross_platform_compare_path(input),
                expected,
                "input: {input:?}"
            );
        }
        // /mnt/<x>/ 开头的 rollout cwd 也整体小写，才能与盘符候选同键。
        assert_eq!(
            normalize_cross_platform_compare_path("/mnt/d/Foo"),
            normalize_cross_platform_compare_path(r"D:\Foo")
        );
    }

    #[test]
    fn filter_sessions_matches_wsl_rollout_against_windows_project_path() {
        let sessions = vec![
            mk_session("wsl", "/mnt/d/Proj/App", 1000),
            mk_session("other", "/mnt/d/Proj/Other", 1000),
        ];
        let filtered = filter_sessions(sessions, r"D:\proj\app", 10);
        assert_eq!(
            filtered.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            vec!["wsl"]
        );
    }

    #[test]
    fn detect_matches_wsl_posix_cwd_against_windows_candidates() {
        // rollout cwd 是 POSIX；候选给 Windows 盘符 / WSL UNC / POSIX 三种都应命中。
        for cand in [
            "I:\\proj",
            r"\\wsl.localhost\Ubuntu\mnt\i\proj",
            "/mnt/i/proj",
        ] {
            let sessions = vec![mk_session("wslhit", "/mnt/i/proj", 1000)];
            let got = detect_in_sessions(sessions, &[cand], after_at(1000)).unwrap();
            assert_eq!(
                got,
                Some("wslhit".to_string()),
                "candidate {cand} should match POSIX rollout cwd"
            );
        }
    }

    mod multi_root {
        use super::super::list_all_sessions_in;
        use crate::services::login_account::SessionScanRoot;
        use std::fs;
        use std::path::Path;

        fn write_rollout(root: &Path, id: &str) {
            let dir = root.join("2026").join("01").join("02");
            fs::create_dir_all(&dir).unwrap();
            let meta = format!(
                r#"{{"type":"session_meta","payload":{{"id":"{id}","cwd":"/work/demo"}}}}"#
            );
            fs::write(dir.join(format!("rollout-{id}.jsonl")), format!("{meta}\n")).unwrap();
        }

        #[test]
        fn lists_default_and_account_sessions_deduped_with_account_tag() {
            let default = tempfile::tempdir().unwrap();
            let account = tempfile::tempdir().unwrap();
            write_rollout(default.path(), "d-1");
            write_rollout(account.path(), "a-1");
            write_rollout(account.path(), "d-1");
            let roots = [
                SessionScanRoot {
                    dir: default.path().to_path_buf(),
                    account_id: None,
                    account_name: None,
                },
                SessionScanRoot {
                    dir: account.path().to_path_buf(),
                    account_id: Some("acc".to_string()),
                    account_name: Some("Work".to_string()),
                },
                SessionScanRoot {
                    dir: default.path().join("missing"),
                    account_id: Some("gone".to_string()),
                    account_name: None,
                },
            ];
            let sessions = list_all_sessions_in(&roots, 10).unwrap();
            let mut ids: Vec<_> = sessions.iter().map(|s| s.id.as_str()).collect();
            ids.sort();
            assert_eq!(ids, ["a-1", "d-1"]);
            let tagged = sessions.iter().find(|s| s.id == "a-1").unwrap();
            assert_eq!(tagged.account_name.as_deref(), Some("Work"));
            assert_eq!(tagged.account_id.as_deref(), Some("acc"));
        }
    }
}
