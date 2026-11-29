//! 终端会话 → 只读对话记录（移动端对话视图，`GET /api/sessions/{id}/conversation`）。
//!
//! 与桌面 Terminal⇄Chat 回看视图同一套解析（`agent_transcript`）：会话 id 经
//! `launch_history.pty_session_id` 找到 CLI 与 resume id，再按 CLI 读原生 JSONL。
//! 文件路径绝不来自调用方。增量靠 `revision`（长度:mtime）+ `after` 游标轮询：
//! 未变化时不解析文件，消息 id 按行生成、追加写稳定，适合做游标。

use crate::models::{
    AgentTranscriptErrorCode, PendingPrompt, PromptOption, SessionConversation, TranscriptMessage,
    DEFAULT_TRANSCRIPT_LIMIT, MAX_TRANSCRIPT_LIMIT,
};
use crate::repository::LaunchRecord;
use crate::services::agent_transcript::{
    decode_transcript_file, locate_transcript_file, page_messages,
};
use regex::Regex;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// 有可读对话记录的 CLI。
pub const CONVERSATION_CLI_TOOLS: &[&str] = &["claude", "codex", "grok"];

/// 查询参数（全部可缺失）。`after` 优先于 `before`。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationQuery {
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// 读取会话对话记录。`record` 为 None = 该 PTY 没有启动记录（无法判断 CLI）。
/// 状态与待确认提示由调用方（路由）补齐。
pub fn read_session_conversation(
    session_id: &str,
    record: Option<&LaunchRecord>,
    query: &ConversationQuery,
) -> SessionConversation {
    read_with_locator(session_id, record, query, locate_transcript_file)
}

/// 文件定位可注入（测试不改进程级 HOME/CLAUDE_CONFIG_DIR）。
fn read_with_locator(
    session_id: &str,
    record: Option<&LaunchRecord>,
    query: &ConversationQuery,
    locate: impl Fn(&str, &str, Option<&str>) -> Option<PathBuf>,
) -> SessionConversation {
    let mut out = SessionConversation {
        session_id: session_id.to_string(),
        ..SessionConversation::default()
    };
    let Some(record) = record else {
        return with_error(out, AgentTranscriptErrorCode::NotFound, "no launch record");
    };
    let cli = record.cli_tool.trim().to_ascii_lowercase();
    if !CONVERSATION_CLI_TOOLS.contains(&cli.as_str()) {
        out.cli_tool = non_empty(Some(&cli)).map(str::to_string);
        return with_error(
            out,
            AgentTranscriptErrorCode::UnsupportedCli,
            "this session has no agent conversation",
        );
    }
    out.supported = true;
    out.cli_tool = Some(cli.clone());
    let Some(resume_id) = non_empty(record.resume_session_id.as_deref()).filter(|id| *id != "new")
    else {
        return with_error(
            out,
            AgentTranscriptErrorCode::NotFound,
            "conversation id not captured yet",
        );
    };
    out.resume_session_id = Some(resume_id.to_string());
    let cwd = non_empty(record.launch_cwd.as_deref()).or(non_empty(Some(&record.project_path)));
    let Some(path) = locate(&cli, resume_id, cwd) else {
        return with_error(
            out,
            AgentTranscriptErrorCode::NotFound,
            "conversation file not found yet",
        );
    };
    out.revision = file_revision(&path);
    if out.revision.is_some() && out.revision == query.since {
        out.unchanged = true;
        return out;
    }
    match decode_transcript_file(&cli, &path) {
        Ok(messages) => page_into(out, messages, &path, query),
        Err(error) => with_error(out, AgentTranscriptErrorCode::IoError, error),
    }
}

fn with_error(
    mut out: SessionConversation,
    code: AgentTranscriptErrorCode,
    message: impl Into<String>,
) -> SessionConversation {
    out.error_code = Some(code);
    out.error_message = Some(message.into());
    out
}

fn file_revision(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(format!("{}:{mtime}", meta.len()))
}

fn page_into(
    mut out: SessionConversation,
    messages: Vec<TranscriptMessage>,
    path: &Path,
    query: &ConversationQuery,
) -> SessionConversation {
    let limit = query
        .limit
        .unwrap_or(DEFAULT_TRANSCRIPT_LIMIT)
        .clamp(1, MAX_TRANSCRIPT_LIMIT) as usize;
    if let Some(after) = non_empty(query.after.as_deref()) {
        let Some(index) = messages.iter().position(|m| m.id == after) else {
            return with_error(
                out,
                AgentTranscriptErrorCode::CursorExpired,
                "conversation changed; reload the latest page",
            );
        };
        let tail = &messages[index + 1..];
        out.has_later = tail.len() > limit;
        out.messages = tail.iter().take(limit).cloned().collect();
        out.has_earlier = true;
        return out;
    }
    let page = page_messages(messages, path, limit, 0, non_empty(query.before.as_deref()));
    if let Some(code) = page.error_code {
        return with_error(out, code, page.error_message.unwrap_or_default());
    }
    out.messages = page.messages;
    out.has_earlier = page.has_earlier;
    out.next_before_message_id = page.next_before_message_id;
    out
}

// ── 待确认提示解析 ─────────────────────────────────────────────

static OPTION_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[❯›>▶➤→»]\s*)?(\d{1,2})[.)]\s+(\S.*)$").expect("option regex")
});

const BOX_CHARS: &[char] = &[
    '│', '┃', '║', '╭', '╮', '╰', '╯', '─', '━', '═', '┌', '┐', '└', '┘', '╔', '╗', '╚', '╝',
];
const MAX_PROMPT_TEXT_LINES: usize = 6;

/// 去掉边框字符与首尾空白。
fn clean_line(line: &str) -> String {
    line.trim()
        .trim_matches(|c: char| BOX_CHARS.contains(&c) || c.is_whitespace())
        .to_string()
}

fn parse_option(line: &str) -> Option<(u32, String)> {
    let caps = OPTION_LINE.captures(line)?;
    let number = caps.get(1)?.as_str().parse().ok()?;
    Some((number, caps.get(2)?.as_str().trim().to_string()))
}

/// 从终端末尾若干行（已去 ANSI）里找最后一组编号选项（1..n 连续）与其上方的提示文本。
/// 找不到选项时 `options` 为空、`text` 为末尾几行，客户端给通用按钮。
pub fn parse_pending_prompt(lines: &[String]) -> PendingPrompt {
    let cleaned: Vec<String> = lines.iter().map(|l| clean_line(l)).collect();
    let Some(last) = cleaned.iter().rposition(|l| parse_option(l).is_some()) else {
        return PendingPrompt {
            text: tail_text(&cleaned, cleaned.len()),
            options: Vec::new(),
        };
    };
    // 自下而上收集选项；中间允许被折行打断（至多 2 行续行）。
    let mut options: Vec<(u32, String)> = Vec::new();
    let mut start = last;
    let mut gap = 0;
    for index in (0..=last).rev() {
        match parse_option(&cleaned[index]) {
            Some((n, label)) if options.last().is_none_or(|(prev, _)| n + 1 == *prev) => {
                options.push((n, label));
                start = index;
                gap = 0;
                if n == 1 {
                    break;
                }
            }
            Some(_) => break,
            None if gap < 2 && !cleaned[index].is_empty() => gap += 1,
            None => break,
        }
    }
    options.reverse();
    if options.first().map(|(n, _)| *n) != Some(1) {
        return PendingPrompt {
            text: tail_text(&cleaned, cleaned.len()),
            options: Vec::new(),
        };
    }
    PendingPrompt {
        text: tail_text(&cleaned, start),
        options: options
            .into_iter()
            .map(|(n, label)| PromptOption {
                key: n.to_string(),
                label,
            })
            .collect(),
    }
}

/// `end` 之前最近的若干非空行（自上而下）。
fn tail_text(cleaned: &[String], end: usize) -> String {
    let mut picked: Vec<&str> = cleaned[..end]
        .iter()
        .rev()
        .filter(|l| !l.is_empty())
        .take(MAX_PROMPT_TEXT_LINES)
        .map(String::as_str)
        .collect();
    picked.reverse();
    picked.join("\n")
}

#[cfg(test)]
#[path = "session_conversation_tests.rs"]
mod tests;
