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
mod tests {
    use super::*;
    use serde_json::json;

    fn row(prompt_id: &str, extra: Value, text: &str) -> String {
        let mut line =
            json!({ "type": "user", "promptId": prompt_id, "message": { "content": text } });
        line.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        format!("{line}\n")
    }

    fn origin_of(content: &str, offset: u64, id: &str) -> Option<PromptOrigin> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        std::fs::write(&path, content).unwrap();
        find_prompt_origin(&path, offset, id)
    }

    #[test]
    fn only_human_label_counts_as_user_even_for_unknown_kinds() {
        let content = [
            row("a", json!({ "origin": { "kind": "human" } }), "<b>看看</b>"),
            row(
                "b",
                json!({ "origin": { "kind": "task-notification" } }),
                "<task-notification>",
            ),
            row(
                "c",
                json!({ "origin": { "kind": "kind-from-the-future" } }),
                "普通文字",
            ),
        ]
        .concat();
        assert_eq!(origin_of(&content, 0, "a"), Some(PromptOrigin::Human));
        assert_eq!(origin_of(&content, 0, "b"), Some(PromptOrigin::Injected));
        assert_eq!(origin_of(&content, 0, "c"), Some(PromptOrigin::Injected));
    }

    #[test]
    fn unlabelled_rows_fall_back_to_the_text_rule() {
        let content = [
            row("a", json!({}), "老版本写的话"),
            row("b", json!({}), "<command-name>/model</command-name>"),
        ]
        .concat();
        assert_eq!(origin_of(&content, 0, "a"), Some(PromptOrigin::Human));
        assert_eq!(origin_of(&content, 0, "b"), Some(PromptOrigin::Injected));
    }

    #[test]
    fn not_written_yet_or_half_written_is_unknown() {
        let first = row("a", json!({ "origin": { "kind": "human" } }), "一");
        assert_eq!(origin_of(&first, 0, "b"), None);
        assert_eq!(origin_of(&first[..first.len() / 2], 0, "a"), None);
        // offset 之前的内容不看
        assert_eq!(origin_of(&first, first.len() as u64, "a"), None);
        assert_eq!(
            find_prompt_origin(Path::new("/nonexistent/t.jsonl"), 0, "a"),
            None
        );
    }
}
