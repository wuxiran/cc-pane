//! 自动标题：从用户第一句话里挑出能认出这件事的一行。
//!
//! prompt 里混着不是用户写的东西（粘贴块标签、截图路径、图片占位、压缩续接的前言），
//! 直接取第一行会得到 `<pasted_content id="f20a">` 或半截截图路径这种认不出来的标题。
use super::{digest, AUTO_TITLE_CHARS};
use regex::Regex;
use std::sync::LazyLock;

/// 一整段粘贴内容。闭合标签可能也带 id；没闭合的（原文被截断）一直吃到结尾。
static PASTE_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<pasted_content\b[^>]*>.*?(?:</pasted_content[^>]*>|\z)").expect("valid regex")
});
static PASTE_TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"</?pasted_content\b[^>]*>").expect("valid regex"));
/// 图片占位 `[Image #1]` / `[Image: source: …]`，以及 CC-Panes 自己的截图路径（存过的标题里可能只剩半截）。
static ATTACHMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[Image(?: #\d+|:[^\]]*)\]|\S*[/\\]\.cc-panes(?:-dev)?[/\\]screenshots[/\\]\S*")
        .expect("valid regex")
});

const CONTINUATION: &str = "This session is being continued from a previous conversation";

/// 会话压缩后 CLI 自己写的前言，不是用户说的话。
fn is_continuation_preamble(prompt: &str) -> bool {
    let start = prompt.trim_start();
    start.starts_with("<artifact-content-authored-by-others") || start.starts_with(CONTINUATION)
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("```"))
        .map(|line| ATTACHMENT.replace_all(line, "").trim().to_string())
        .find(|line| !line.is_empty())
}

/// 标题：第一行有内容的文字的前 [`AUTO_TITLE_CHARS`] 字。优先用户自己写的，
/// 整条都是粘贴内容时才取粘贴内容的第一行；只有附件时返回 `None`（等下一句话再定）。
pub fn title_from_prompt(prompt: &str) -> Option<String> {
    if is_continuation_preamble(prompt) {
        return None;
    }
    let line = first_line(&PASTE_BLOCK.replace_all(prompt, "\n"))
        .or_else(|| first_line(&PASTE_TAG.replace_all(prompt, "\n")))?;
    Some(digest::truncate_chars(&line, AUTO_TITLE_CHARS))
}

/// 存下的标题截到过 [`AUTO_TITLE_CHARS`] 字，前言只剩半句。
fn is_truncated_preamble(title: &str) -> bool {
    title
        .trim()
        .strip_suffix('…')
        .is_some_and(|head| head.len() >= 20 && CONTINUATION.starts_with(head.trim_end()))
}

/// 旧版本存下的自动标题是不是上面那些噪音。
fn is_noise(title: &str) -> bool {
    is_continuation_preamble(title)
        || is_truncated_preamble(title)
        || PASTE_TAG.is_match(title)
        || ATTACHMENT.is_match(title)
}

/// 展示用标题：存下的自动标题是噪音时，从会话的 prompt 里重新挑一个；挑不出来就保持原样。
pub fn display_title<'a>(stored: &str, prompts: impl Iterator<Item = &'a str>) -> String {
    if !is_noise(stored) {
        return stored.to_string();
    }
    prompts
        .filter_map(title_from_prompt)
        .next()
        .unwrap_or_else(|| stored.to_string())
}

#[cfg(test)]
#[path = "title_tests.rs"]
mod tests;
