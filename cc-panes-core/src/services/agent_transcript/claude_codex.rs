//! Claude / Codex 原生 JSONL → TranscriptMessage。
//!
//! 只读、按 session id 精确匹配文件名。工具输入/输出按 [`MAX_TOOL_TEXT_CHARS`] 截断：
//! 一条工具结果可达数 MB，而消费方（对话视图、复制为 Markdown）都不需要完整内容；
//! 要原始内容走「导出完整记录」。

use super::prompt_origin::{is_injected_prompt, labelled_origin, PromptOrigin};
use crate::models::{TranscriptMessage, TranscriptRole};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_TOOL_TEXT_CHARS: usize = 2_000;

const CODEX_INJECTED_PREFIXES: &[&str] = &[
    "<environment_context>",
    "<user_instructions>",
    "<turn_aborted>",
    "<permissions instructions>",
    "# AGENTS.md instructions",
];

fn is_injected(text: &str, prefixes: &[&str]) -> bool {
    let text = text.trim_start();
    prefixes.iter().any(|prefix| text.starts_with(prefix))
}

fn truncate_tool_text(text: &str) -> String {
    if text.chars().count() <= MAX_TOOL_TEXT_CHARS {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX_TOOL_TEXT_CHARS).collect();
    format!("{head}…")
}

fn timestamp_ms(line: &Value) -> Option<i64> {
    let raw = line.get("timestamp")?.as_str()?;
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|time| time.timestamp_millis())
}

fn message(
    id: String,
    role: TranscriptRole,
    text: String,
    tool_name: Option<String>,
    timestamp_ms: Option<i64>,
) -> TranscriptMessage {
    TranscriptMessage {
        id,
        role,
        text,
        tool_name,
        timestamp_ms,
    }
}

/// `tool_result.content` 可能是字符串或 `[{type:text,text}]`。
fn claude_tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn decode_claude_block(
    block: &Value,
    id: String,
    is_user: bool,
    timestamp: Option<i64>,
) -> Option<TranscriptMessage> {
    let text_of = |key: &str| block.get(key).and_then(Value::as_str).unwrap_or_default();
    match block.get("type").and_then(Value::as_str)? {
        "text" => {
            let text = text_of("text");
            if text.trim().is_empty() || (is_user && is_injected_prompt(text)) {
                return None;
            }
            let role = if is_user {
                TranscriptRole::User
            } else {
                TranscriptRole::Assistant
            };
            Some(message(id, role, text.to_string(), None, timestamp))
        }
        "thinking" => {
            let text = text_of("thinking");
            (!text.trim().is_empty()).then(|| {
                message(
                    id,
                    TranscriptRole::Reasoning,
                    text.to_string(),
                    None,
                    timestamp,
                )
            })
        }
        "tool_use" => Some(message(
            id,
            TranscriptRole::Tool,
            truncate_tool_text(&block.get("input").map(Value::to_string).unwrap_or_default()),
            block
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string),
            timestamp,
        )),
        "tool_result" => Some(message(
            id,
            TranscriptRole::Tool,
            truncate_tool_text(&claude_tool_result_text(block.get("content"))),
            None,
            timestamp,
        )),
        _ => None,
    }
}

/// 解码一行 Claude 记录。子 agent（`isSidechain`）与注入消息（`isMeta`）不属于主对话。
pub fn decode_claude_line(raw: &str, line_no: usize) -> Vec<TranscriptMessage> {
    let Ok(line) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let kind = line.get("type").and_then(Value::as_str).unwrap_or_default();
    let is_user = match kind {
        "user" => true,
        "assistant" => false,
        _ => return Vec::new(),
    };
    let flag = |key: &str| line.get(key).and_then(Value::as_bool).unwrap_or(false);
    if flag("isMeta") || flag("isSidechain") {
        return Vec::new();
    }
    // 后台任务通知、自动续跑也是 user 行，但不是用户说的（压缩摘要照旧显示）。
    if is_user
        && !flag("isCompactSummary")
        && labelled_origin(&line) == Some(PromptOrigin::Injected)
    {
        return Vec::new();
    }
    let timestamp = timestamp_ms(&line);
    // 流式写入时同一消息会拆到多行，uuid 逐行唯一；没有 uuid 时退回行号。
    let base = line
        .get("uuid")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("L{line_no}"));
    let content = line.get("message").and_then(|value| value.get("content"));
    match content {
        Some(Value::String(text)) => decode_claude_block(
            &serde_json::json!({ "type": "text", "text": text }),
            format!("{base}:0"),
            is_user,
            timestamp,
        )
        .into_iter()
        .collect(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                decode_claude_block(block, format!("{base}:{index}"), is_user, timestamp)
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn codex_message_text(payload: &Value) -> String {
    payload
        .get("content")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn codex_reasoning_text(payload: &Value) -> String {
    payload
        .get("summary")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// 解码一行 Codex rollout。只取 `response_item`：`event_msg` 是同一内容的 UI 事件，
/// 一起取会重复。
pub fn decode_codex_line(raw: &str, line_no: usize) -> Option<TranscriptMessage> {
    let line = serde_json::from_str::<Value>(raw).ok()?;
    if line.get("type").and_then(Value::as_str) != Some("response_item") {
        return None;
    }
    let payload = line.get("payload")?;
    let id = format!("L{line_no}");
    let timestamp = timestamp_ms(&line);
    let text_of = |key: &str| payload.get(key).and_then(Value::as_str).unwrap_or_default();
    let tool_name = || {
        payload
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let (role, text, name) = match payload.get("type").and_then(Value::as_str)? {
        "message" => {
            let text = codex_message_text(payload);
            match payload.get("role").and_then(Value::as_str)? {
                "user" if !is_injected(&text, CODEX_INJECTED_PREFIXES) => {
                    (TranscriptRole::User, text, None)
                }
                "assistant" => (TranscriptRole::Assistant, text, None),
                _ => return None,
            }
        }
        "reasoning" => (
            TranscriptRole::Reasoning,
            codex_reasoning_text(payload),
            None,
        ),
        "function_call" => (
            TranscriptRole::Tool,
            truncate_tool_text(text_of("arguments")),
            tool_name(),
        ),
        "custom_tool_call" => (
            TranscriptRole::Tool,
            truncate_tool_text(text_of("input")),
            tool_name(),
        ),
        "function_call_output" | "custom_tool_call_output" => (
            TranscriptRole::Tool,
            truncate_tool_text(text_of("output")),
            None,
        ),
        _ => return None,
    };
    if text.trim().is_empty() && name.is_none() {
        return None;
    }
    Some(message(id, role, text, name, timestamp))
}

pub fn read_claude_messages(path: &Path) -> Result<Vec<TranscriptMessage>, String> {
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    Ok(content
        .lines()
        .enumerate()
        .flat_map(|(index, line)| decode_claude_line(line, index))
        .collect())
}

pub fn read_codex_messages(path: &Path) -> Result<Vec<TranscriptMessage>, String> {
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    Ok(content
        .lines()
        .enumerate()
        .filter_map(|(index, line)| decode_codex_line(line, index))
        .collect())
}

/// `<root>/<encoded-project>/<session>.jsonl`。id 已由调用方校验不含路径分隔符。
pub fn find_claude_file<'a>(
    session_id: &str,
    roots: impl IntoIterator<Item = &'a Path>,
) -> Option<PathBuf> {
    let file_name = format!("{session_id}.jsonl");
    roots.into_iter().find_map(|root| {
        fs::read_dir(root)
            .ok()?
            .flatten()
            .map(|project| project.path().join(&file_name))
            .find(|candidate| candidate.is_file())
    })
}

fn find_codex_file_under(dir: &Path, suffix: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_codex_file_under(&path, suffix) {
                return Some(found);
            }
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(suffix))
        {
            return Some(path);
        }
    }
    None
}

/// `<sessions>/YYYY/MM/DD/rollout-<time>-<session>.jsonl`。
pub fn find_codex_file<'a>(
    session_id: &str,
    roots: impl IntoIterator<Item = &'a Path>,
) -> Option<PathBuf> {
    let suffix = format!("-{session_id}.jsonl");
    roots
        .into_iter()
        .find_map(|root| find_codex_file_under(root, &suffix))
}

#[cfg(test)]
#[path = "claude_codex_tests.rs"]
mod tests;
