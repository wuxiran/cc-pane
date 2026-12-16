//! 一条 Claude「用户消息」到底是不是人说的。
//!
//! Claude Code 把后台任务通知、自动续跑也当作 user 消息提交，`UserPromptSubmit` hook 一样会触发，
//! 载荷里没有来源。来源只写在转录里：`origin.kind`（`human` / `task-notification` / …），
//! 且与 hook 载荷共用同一个 prompt id。实测 hook 返回后 50–160ms 这一行才落盘，
//! 所以必须在 hook 响应之后去等，不能在 hook 里同步读。
//!
//! 认 `human` 而不是列举系统消息：以后新增的系统消息不用再补名单。
//! 名单（[`is_injected_prompt`]）只兜底没有来源标记的行（旧版 CLI、slash 命令）。
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// CLI 自动注入、不是用户亲手输入的内容。
pub(super) const CLAUDE_INJECTED_PREFIXES: &[&str] = &[
    "<system-reminder>",
    "<local-command-",
    "<command-name>",
    "<command-message>",
    "<task-notification>",
];
/// 一次最多读这么多新增内容（带图片的 prompt 一行可达数 MB）。
const MAX_APPENDED_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptOrigin {
    Human,
    Injected,
}

/// 只看文本的兜底判断。
pub fn is_injected_prompt(text: &str) -> bool {
    let text = text.trim_start();
    CLAUDE_INJECTED_PREFIXES
        .iter()
        .any(|prefix| text.starts_with(prefix))
}

/// 转录行自带的来源标记；没有标记返回 `None`。
pub fn labelled_origin(line: &Value) -> Option<PromptOrigin> {
    let flag = |key: &str| line.get(key).and_then(Value::as_bool).unwrap_or(false);
    if flag("isMeta") || flag("isCompactSummary") {
        return Some(PromptOrigin::Injected);
    }
    let kind = line.get("origin")?.get("kind")?.as_str()?;
    Some(if kind == "human" {
        PromptOrigin::Human
    } else {
        PromptOrigin::Injected
    })
}

fn first_text(line: &Value) -> Option<&str> {
    match line.get("message")?.get("content")? {
        Value::String(text) => Some(text),
        Value::Array(parts) => parts
            .iter()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .find_map(|part| part.get("text").and_then(Value::as_str)),
        _ => None,
    }
}

/// 在转录从 `offset` 起新增的内容里找 `prompt_id` 那条 prompt 的来源。还没写到返回 `None`。
pub fn find_prompt_origin(path: &Path, offset: u64, prompt_id: &str) -> Option<PromptOrigin> {
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_APPENDED_BYTES).read_to_end(&mut bytes).ok()?;
    // 写了一半的行解析失败，当作还没写到。
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|line| line.contains(prompt_id))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| {
            line.get("type").and_then(Value::as_str) == Some("user")
                && line.get("promptId").and_then(Value::as_str) == Some(prompt_id)
        })
        .find_map(|line| {
            // 同一 prompt id 下还有 tool_result 行，没有正文，跳过。
            let text = first_text(&line)?;
            Some(
                labelled_origin(&line).unwrap_or(if is_injected_prompt(text) {
                    PromptOrigin::Injected
                } else {
                    PromptOrigin::Human
                }),
            )
        })
}

#[cfg(test)]
#[path = "prompt_origin_tests.rs"]
mod tests;
