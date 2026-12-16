use super::*;
use serde_json::json;

fn row(prompt_id: &str, extra: Value, text: &str) -> String {
    let mut line = json!({ "type": "user", "promptId": prompt_id, "message": { "content": text } });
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
