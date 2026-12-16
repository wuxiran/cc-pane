use super::*;

const SHOT: &str = "/Users/me/.cc-panes/screenshots/screenshot_20261215_143511_066_09f371ff.png";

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
    // 压缩续接的前言存进来时已被截断
    let preamble = "This session is being continued from a previous conversation that ran out";
    let cut = digest::truncate_chars(preamble, AUTO_TITLE_CHARS);
    assert_eq!(
        display_title(&cut, [preamble, "退出再打开"].into_iter()),
        "退出再打开"
    );
    assert_eq!(
        display_title("正常标题", ["别的话"].into_iter()),
        "正常标题"
    );
}
