//! fallback 确定性摘要（docs/118 §6.4）：零成本、不接模型。
//!
//! 思路同 `chatHandoffSummary.ts`：
//! - 目标 = 首个 prompt
//! - 停在哪 = 最后一条 assistant 消息的首句
//! - 在等你什么 = 会话在等输入时，最后一条 assistant 消息里最后一个问句
//!
//! 只读会话记录尾部（最多 [`TAIL_BYTES`]），按各 CLI 的记录格式逐行解码。
use crate::models::{TranscriptMessage, TranscriptRole};
use crate::services::cli_sessions::store;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// 只读会话记录最后这么多字节：最后一条回复几乎总在这里面。
pub const TAIL_BYTES: u64 = 512 * 1024;
/// 摘要字段上限（字符）。
pub const FIELD_MAX_CHARS: usize = 160;

/// 截断到 `max_chars` 个字符，超出时以省略号收尾。
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// 去掉 markdown 前缀噪音（标题井号、列表符号、引用符、代码围栏）后的一行。
fn clean_line(line: &str) -> &str {
    line.trim()
        .trim_start_matches(['#', '>', '*', '-', '•'])
        .trim()
}

fn is_sentence_end(ch: char) -> bool {
    matches!(ch, '。' | '！' | '？' | '.' | '!' | '?' | '；' | ';')
}

/// 文本里的句子（按中英文句末标点与换行切），已去掉空句与代码围栏。
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for raw_line in text.lines() {
        if raw_line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let line = clean_line(raw_line);
        if line.is_empty() {
            continue;
        }
        let mut current = String::new();
        let chars: Vec<char> = line.chars().collect();
        for (index, ch) in chars.iter().enumerate() {
            current.push(*ch);
            // 英文句点后紧跟非空白（如 `a.rs`、`1.5`）不算句末。
            let next_is_break = chars.get(index + 1).is_none_or(|next| next.is_whitespace());
            if is_sentence_end(*ch) && (*ch != '.' || next_is_break) {
                let sentence = current.trim().to_string();
                if !sentence.is_empty() {
                    out.push(sentence);
                }
                current.clear();
            }
        }
        let rest = current.trim();
        if !rest.is_empty() {
            out.push(rest.to_string());
        }
    }
    out
}

/// 首句（用作「停在哪」）。
pub fn first_sentence(text: &str) -> Option<String> {
    sentences(text)
        .into_iter()
        .next()
        .map(|sentence| truncate_chars(&sentence, FIELD_MAX_CHARS))
}

/// 最后一个问句（用作「在等你什么」）。没有问句时返回 `None`。
pub fn last_question(text: &str) -> Option<String> {
    sentences(text)
        .into_iter()
        .rev()
        .find(|sentence| sentence.ends_with('?') || sentence.ends_with('？'))
        .map(|sentence| truncate_chars(&sentence, FIELD_MAX_CHARS))
}

/// 回复开头的纯文本预览（通知卡用）：去掉 markdown 记号、代码块、表格分隔行和空行，保留换行。
pub fn plain_preview(text: &str, max_chars: usize) -> Option<String> {
    let mut lines = Vec::new();
    let mut in_fence = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let is_rule = line
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | ' ' | '*'));
        if in_fence || is_rule {
            continue;
        }
        let line = line.trim_start_matches(['#', '>']).trim_start();
        let line = match line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            Some(item) => format!("• {item}"),
            None => line.to_string(),
        };
        lines.push(strip_links(&line.replace("**", "").replace('`', "")));
    }
    let plain = lines.join("\n");
    (!plain.trim().is_empty()).then(|| truncate_chars(&plain, max_chars))
}

/// `[文字](地址)` → `文字`。
fn strip_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let link = after
            .find("](")
            .and_then(|mid| after[mid..].find(')').map(|end| (mid, mid + end)));
        match link {
            Some((mid, end)) if !after[..mid].contains('[') => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..mid]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// 读会话记录尾部，返回最后一条主对话 assistant 正文。
pub fn last_assistant_message(cli_tool: &str, transcript_path: &Path) -> Option<String> {
    let text = read_tail(transcript_path)?;
    last_assistant_in_lines(cli_tool, &text.lines().collect::<Vec<_>>())
}

/// 最近一轮的（用户说的话，AI 最后的回复）。只看最后一条用户消息之后的回复，
/// 这一轮没有回复就是 `None`，不拿上一轮的顶替。
pub fn last_turn_exchange(
    cli_tool: &str,
    transcript_path: &Path,
) -> (Option<String>, Option<String>) {
    let Some(text) = read_tail(transcript_path) else {
        return (None, None);
    };
    last_turn_in_lines(cli_tool, &text.lines().collect::<Vec<_>>())
}

/// [`last_turn_exchange`] 的纯逻辑部分（便于测试）。
pub fn last_turn_in_lines(cli_tool: &str, lines: &[&str]) -> (Option<String>, Option<String>) {
    let mut reply = None;
    for (index, line) in lines.iter().enumerate().rev() {
        for message in decode_line(cli_tool, line, index).into_iter().rev() {
            if message.text.trim().is_empty() {
                continue;
            }
            match message.role {
                TranscriptRole::User => return (Some(message.text), reply),
                TranscriptRole::Assistant if reply.is_none() => reply = Some(message.text),
                _ => {}
            }
        }
    }
    (None, reply)
}

/// 读文件末尾 [`TAIL_BYTES`]，去掉开头可能的半行。
fn read_tail(transcript_path: &Path) -> Option<String> {
    let mut file = File::open(transcript_path).ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if start == 0 {
        return Some(text);
    }
    // 从文件中间截断时第一行多半是半行 JSON，丢掉。
    Some(
        text.split_once('\n')
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_default(),
    )
}

/// [`last_assistant_message`] 的纯逻辑部分（便于测试）。
pub fn last_assistant_in_lines(cli_tool: &str, lines: &[&str]) -> Option<String> {
    for (index, line) in lines.iter().enumerate().rev() {
        if let Some(message) =
            decode_line(cli_tool, line, index)
                .into_iter()
                .rev()
                .find(|message| {
                    message.role == TranscriptRole::Assistant && !message.text.trim().is_empty()
                })
        {
            return Some(message.text);
        }
    }
    None
}

/// 认不出 CLI 时按 Claude 读：普通 shell 里手动跑的、又有 hook 上报记录路径的基本就是它。
fn decode_line(cli_tool: &str, line: &str, index: usize) -> Vec<TranscriptMessage> {
    store(cli_tool)
        .and_then(|store| store.transcript_reader())
        .or_else(|| store("claude")?.transcript_reader())
        .map(|reader| reader.decode_line(line, index))
        .unwrap_or_default()
}

/// 一段会话的 fallback 摘要四字段。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FallbackFields {
    pub goal: Option<String>,
    pub stopped_at: Option<String>,
    pub needs_you: Option<String>,
}

/// 回复以问句收尾（最后一句是问句）时返回这句：agent 停下来问你了。
pub fn closing_question(text: &str) -> Option<String> {
    let last = sentences(text).into_iter().last()?;
    (last.ends_with('?') || last.ends_with('？')).then(|| truncate_chars(&last, FIELD_MAX_CHARS))
}

/// 由首个 prompt 与最后一条回复拼 fallback 摘要。`waiting` = 会话此刻在等输入。
///
/// 「在等你什么」：等输入时取回复里最后一个问句；没在等输入时只认以问句收尾的回复
/// （正文中间顺带的反问不算），对应 docs/118 §5「摘要 needsYou 非空且会话空闲」。
pub fn fallback_fields(
    first_prompt: Option<&str>,
    last_assistant: Option<&str>,
    waiting: bool,
) -> FallbackFields {
    FallbackFields {
        goal: first_prompt
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| truncate_chars(text, FIELD_MAX_CHARS)),
        stopped_at: last_assistant.and_then(first_sentence),
        needs_you: if waiting {
            last_assistant.and_then(last_question)
        } else {
            last_assistant.and_then(closing_question)
        },
    }
}

#[cfg(test)]
mod decoder_tests {
    use super::last_assistant_in_lines;

    /// 每个 CLI 用自己的格式解；认不出的 CLI（普通 shell）按 Claude 读。
    #[test]
    fn last_reply_uses_the_format_of_its_cli() {
        let claude = r#"{"type":"assistant","uuid":"a","message":{"content":"from claude"}}"#;
        let grok = r#"{"type":"assistant","id":"a1","content":"from grok"}"#;
        let last = |cli: &str, line: &str| last_assistant_in_lines(cli, &[line, "not json"]);
        assert_eq!(last("claude", claude).as_deref(), Some("from claude"));
        assert_eq!(last("none", claude).as_deref(), Some("from claude"));
        assert_eq!(last("grok", grok).as_deref(), Some("from grok"));
        assert_eq!(last("grok", claude), None);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::plain_preview;

    /// 只认本轮：最后一条用户消息之后没有回复时，不拿上一轮的回复顶替。
    #[test]
    fn last_turn_never_borrows_the_previous_reply() {
        let line = |role: &str, kind: &str, text: &str| {
            serde_json::json!({
                "type": "response_item",
                "payload": {"type": "message", "role": role, "content": [{"type": kind, "text": text}]}
            })
            .to_string()
        };
        let (u1, a1, a2, u2) = (
            line("user", "input_text", "问一"),
            line("assistant", "output_text", "进展"),
            line("assistant", "output_text", "答一"),
            line("user", "input_text", "问二"),
        );
        assert_eq!(
            super::last_turn_in_lines("codex", &[&u1, &a1, &a2]),
            (Some("问一".into()), Some("答一".into()))
        );
        assert_eq!(
            super::last_turn_in_lines("codex", &[&u1, &a2, &u2]),
            (Some("问二".into()), None)
        );
    }

    #[test]
    fn preview_reads_as_plain_text() {
        let reply = "## 结果\n\n**已停**，见 [#12](https://x.y/12) 和 `a.rs`。\n\n- 第一项\n\n```sh\nrm x\n```\n| 列 | 值 |\n|---|---|\n数组 a[0] 不动";
        assert_eq!(
            plain_preview(reply, 600).as_deref(),
            Some("结果\n已停，见 #12 和 a.rs。\n• 第一项\n| 列 | 值 |\n数组 a[0] 不动")
        );
        assert_eq!(plain_preview("一二三四五", 4).as_deref(), Some("一二三…"));
        assert_eq!(plain_preview("```\ncode\n```\n---", 10), None);
    }
}
