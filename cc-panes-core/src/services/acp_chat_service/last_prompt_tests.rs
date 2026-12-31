use super::*;
use serde_json::json;

fn prompt(origin: &str, texts: &[&str]) -> Value {
    let blocks: Vec<Value> = texts
        .iter()
        .map(|text| json!({"type": "text", "text": text}))
        .collect();
    json!({"promptId": "p", "origin": origin, "blocks": blocks})
}

fn user_chunk(text: &str) -> Value {
    json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text}}})
}

fn agent_chunk() -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}})
}

fn phase(phase: &str) -> Value {
    json!({"phase": phase})
}

#[test]
fn keeps_the_newest_message_the_user_sent() {
    let mut last = LastPrompt::default();
    assert_eq!(last.text(), None);
    last.observe("user_prompt", &prompt("desktop", &["修登录"]));
    last.observe("user_prompt", &prompt("device:iPhone", &["  好  "]));
    assert_eq!(last.text(), Some("好"));
    last.observe("user_prompt", &prompt("desktop", &[&"长".repeat(300)]));
    assert_eq!(last.text().unwrap().chars().count(), 200);
}

#[test]
fn skips_text_the_user_did_not_write() {
    let mut last = LastPrompt::default();
    last.observe(
        "user_prompt",
        &prompt("desktop", &["<handoff_context>\n旧对话", "接着做"]),
    );
    assert_eq!(last.text(), Some("接着做"));
    for payload in [
        prompt("desktop", &["[worker-report] id=1 status=completed"]),
        prompt("desktop", &["<system-reminder>x"]),
        prompt("bot:reviewer", &["看一下"]),
        prompt("im", &["在吗"]),
        prompt("desktop", &[]),
    ] {
        last.observe("user_prompt", &payload);
        assert_eq!(last.text(), Some("接着做"), "{payload}");
    }
}

#[test]
fn reopened_chat_takes_the_last_replayed_message() {
    let mut last = LastPrompt::default();
    last.observe("history_replay", &phase("begin"));
    for update in [
        user_chunk("第一句"),
        agent_chunk(),
        user_chunk("第二"),
        user_chunk("句"),
        user_chunk("[Image reference: a.png]"),
        agent_chunk(),
        user_chunk("<task-notification>done"),
    ] {
        last.observe("update", &update);
    }
    assert_eq!(last.text(), None, "a replay counts only once committed");
    last.observe("history_replay", &phase("commit"));
    assert_eq!(last.text(), Some("第二句"));
    last.observe("update", &user_chunk("echo"));
    assert_eq!(last.text(), Some("第二句"), "live echoes are ignored");
}

#[test]
fn aborted_or_empty_replay_keeps_what_was_known() {
    let mut last = LastPrompt::default();
    last.observe("user_prompt", &prompt("desktop", &["原来的"]));
    last.observe("history_replay", &phase("begin"));
    last.observe("update", &user_chunk("半截"));
    last.observe("history_replay", &phase("abort"));
    assert_eq!(last.text(), Some("原来的"));
    last.observe("history_replay", &phase("begin"));
    last.observe("history_replay", &phase("commit"));
    assert_eq!(last.text(), Some("原来的"));
}

#[test]
fn restored_transcript_fills_in_only_when_nothing_newer_is_known() {
    let restore = json!({"items": [
        {"type": "user", "id": "1", "text": "旧的一句"},
        {"type": "assistant", "id": "2", "text": "答"},
        {"type": "user", "id": "3", "text": "[worker-alert] id=1"},
    ]});
    let mut last = LastPrompt::default();
    last.observe("transcript_restore", &restore);
    assert_eq!(last.text(), Some("旧的一句"));
    last.observe("user_prompt", &prompt("desktop", &["新的一句"]));
    last.observe("transcript_restore", &restore);
    assert_eq!(last.text(), Some("新的一句"));
}
