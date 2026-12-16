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
