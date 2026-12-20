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

#[test]
fn system_injected_prompts_have_no_user_text() {
    use super::user_text;
    assert_eq!(
        user_text("<artifact-content-authored-by-others/>\nThe summarized conversation included …"),
        None
    );
    assert_eq!(
        user_text(
            "This session is being continued from a previous conversation that ran out of context."
        ),
        None
    );
    assert_eq!(
        user_text("<task-notification>\n<task-id>1</task-id>\n</task-notification>"),
        None
    );
    assert_eq!(
        user_text("<system-reminder>\nnote\n</system-reminder>"),
        None
    );
    assert_eq!(user_text("   "), None);
}

#[test]
fn wrappers_are_stripped_down_to_what_the_user_typed() {
    use super::user_text;
    assert_eq!(
        user_text("<system-reminder>ctx</system-reminder>\n帮我看看这个报错").as_deref(),
        Some("帮我看看这个报错")
    );
    assert_eq!(
        user_text("<pasted_content id=\"5196\">\n一大段日志\n</pasted_content>\n好的 按这个改")
            .as_deref(),
        Some("好的 按这个改")
    );
    // 只有粘贴内容时留内容、去标签
    assert_eq!(
        user_text("<pasted_content id=\"af00\">任务：整理现场数据</pasted_content>").as_deref(),
        Some("任务：整理现场数据")
    );
    assert_eq!(user_text("普通的一句话").as_deref(), Some("普通的一句话"));
}

#[test]
fn stored_titles_starting_with_system_wrappers_are_rederived() {
    use super::display_title;
    let stored = "<task-notification> <task-id>9</task-id>…";
    assert_eq!(
        display_title(stored, ["真正的第一句"].into_iter()),
        "真正的第一句"
    );
    let artifact =
        "<artifact-content-authored-by-others/> The summarized conversation included Arti…";
    assert_eq!(
        display_title(artifact, ["正经标题"].into_iter()),
        "正经标题"
    );
    assert_eq!(
        super::title_from_prompt("<task-notification>x</task-notification>"),
        None
    );
}

#[test]
fn codex_image_tag_and_session_ids_are_not_titles() {
    assert_eq!(
        title_from_prompt("<image name=[Image #1] path=\"/var/folders/tp/x/codex-clipboard-0Ys.png\">\n</image>\n[Image #1]  看下我们kling的问题").as_deref(),
        Some("看下我们kling的问题")
    );
    assert_eq!(
        title_from_prompt("2236b786-f4d1-4fd5-bc7f-f1a67803d5ae 这个ccpid崩了 你继续他的工作")
            .as_deref(),
        Some("这个ccpid崩了 你继续他的工作")
    );
    assert_eq!(
        title_from_prompt("tab-68768c89-4726-43fe-b71a-fb6d8803ef10\n看下这个会话的月报")
            .as_deref(),
        Some("看下这个会话的月报")
    );
    // 旧版本存下的这类标题按噪音重挑
    assert_eq!(
        display_title(
            "<image name= path=\"/var/folders/tp/j8f6…",
            ["<image name=[Image #1] path=\"/a.png\">\n</image>\n看下kling"].into_iter()
        ),
        "看下kling"
    );
}
