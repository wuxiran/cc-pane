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

/// 会话压缩后 CLI 自己写的前言，不是用户说的话。
fn is_continuation_preamble(prompt: &str) -> bool {
    let start = prompt.trim_start();
    start.starts_with("<artifact-content-authored-by-others")
        || start.starts_with("This session is being continued from a previous conversation")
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

/// 旧版本存下的自动标题是不是上面那些噪音。
fn is_noise(title: &str) -> bool {
    is_continuation_preamble(title) || PASTE_TAG.is_match(title) || ATTACHMENT.is_match(title)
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
mod tests {
    use super::*;

    const SHOT: &str =
        "/Users/me/.cc-panes/screenshots/screenshot_20261215_143511_066_09f371ff.png";

    #[test]
    fn plain_prompt_uses_its_first_line() {
        assert_eq!(
            title_from_prompt("\n```\n修复登录页\n第二行").as_deref(),
            Some("修复登录页")
        );
        // 普通路径是内容，不动
        assert_eq!(
            title_from_prompt("/repo/src/main.rs 看看").as_deref(),
            Some("/repo/src/main.rs 看看")
        );
    }

    #[test]
    fn attachments_are_dropped_from_the_title() {
        let prompt = format!("{SHOT} 看看为什么");
        assert_eq!(title_from_prompt(&prompt).as_deref(), Some("看看为什么"));
        assert_eq!(
            title_from_prompt("[Image #3] 边缘会加粗").as_deref(),
            Some("边缘会加粗")
        );
        assert_eq!(
            title_from_prompt(r"C:\Users\me\.cc-panes-dev\screenshots\a.png 看看").as_deref(),
            Some("看看")
        );
        assert_eq!(title_from_prompt(SHOT), None);
    }

    #[test]
    fn users_own_words_win_over_pasted_content() {
        let prompt =
            "<pasted_content id=\"5196\">\n好嘞\n</pasted_content id=\"5196\">\n\n 做个skills给他";
        assert_eq!(title_from_prompt(prompt).as_deref(), Some("做个skills给他"));
        // 整条都是粘贴内容（含被截断、没闭合的）：取粘贴内容第一行
        assert_eq!(
            title_from_prompt("<pasted_content id=\"f20a\">\nHi, here are the specs").as_deref(),
            Some("Hi, here are the specs")
        );
    }

    #[test]
    fn compaction_preamble_is_not_a_title() {
        assert_eq!(
            title_from_prompt("<artifact-content-authored-by-others/>\nThe summarized…"),
            None
        );
    }

    #[test]
    fn stored_noise_titles_are_rederived_from_prompts() {
        let prompt = format!("{SHOT} 看看为什么");
        let stored = "/Users/me/.cc-panes/screenshots/sc…";
        assert_eq!(
            display_title(stored, [prompt.as_str()].into_iter()),
            "看看为什么"
        );
        assert_eq!(display_title(stored, std::iter::empty()), stored);
        assert_eq!(
            display_title("正常标题", ["别的话"].into_iter()),
            "正常标题"
        );
    }
}
