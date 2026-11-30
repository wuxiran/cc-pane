//! 与 web/components/agentchat/chatHandoffSummary.test.ts 同一组用例 + 预览 / 引擎选择。
use super::*;
use serde_json::json;

fn user(text: &str) -> Value {
    json!({"type": "user", "id": "u", "at": 1, "text": text})
}

fn assistant(text: &str) -> Value {
    json!({"type": "assistant", "id": "a", "at": 1, "text": text})
}

fn sub_agent(text: &str) -> Value {
    json!({"type": "assistant", "id": "s", "at": 1, "text": text, "parentToolCallId": "task-1"})
}

fn edit(path: &str, status: &str) -> Value {
    json!({"type": "tool_call", "id": "t", "at": 1, "call": {
        "toolCallId": "c", "kind": "edit", "status": status,
        "content": [{"type": "diff", "path": path, "oldText": "a", "newText": "b"}]
    }})
}

fn opts() -> HandoffSummaryOptions<'static> {
    HandoffSummaryOptions::new("Claude Code · Sonnet", "Codex")
}

fn summary(items: &[Value], options: &HandoffSummaryOptions<'_>) -> Option<String> {
    build_handoff_summary(
        &collect_handoff_messages(items),
        &collect_edited_files(items),
        options,
    )
}

#[test]
fn returns_none_when_there_is_nothing_to_hand_off() {
    let notice = json!({"type": "notice", "id": "n", "at": 1, "text": "x"});
    assert!(summary(std::slice::from_ref(&notice), &opts()).is_none());
    assert!(plan_handoff(&[notice], &opts()).is_none());
}

#[test]
fn keeps_every_turn_in_order_skipping_sub_agent_and_notices() {
    let items = vec![
        user("Fix the bug"),
        assistant("Looking"),
        edit("src/a.ts", "completed"),
        assistant("Done"),
        sub_agent("sub-agent noise"),
        json!({"type": "notice", "id": "n", "at": 1, "text": "notice"}),
        user("Thanks"),
    ];
    let roles: Vec<HandoffRole> = collect_handoff_messages(&items)
        .into_iter()
        .map(|m| m.role)
        .collect();
    assert_eq!(
        roles,
        [HandoffRole::User, HandoffRole::Assistant, HandoffRole::User]
    );
    let text = summary(&items, &opts()).unwrap();
    assert!(text.starts_with(HANDOFF_CONTEXT_PREFIX));
    assert!(text.ends_with("</handoff_context>"));
    assert!(text.contains("Claude Code · Sonnet"));
    assert!(text.contains("[User]\nFix the bug"));
    assert!(text.contains("[Assistant]\nLooking\n\nDone"));
    assert!(!text.contains("sub-agent noise"));
    assert!(!text.contains("omitted"));
    assert!(text.find("Fix the bug") < text.find("Thanks"));
    assert!(text.contains("## Files changed in this conversation\n- src/a.ts"));
}

#[test]
fn truncates_a_single_oversized_message_by_chars() {
    let mut options = opts();
    options.max_message_chars = 100;
    let text = summary(&[user(&"字".repeat(5000))], &options).unwrap();
    assert!(text.contains("…[truncated]"));
    assert!(text.chars().count() < 1000);
}

#[test]
fn keeps_first_prompt_plus_recent_turns_and_notes_omission() {
    let mut items = vec![user("ORIGINAL TASK")];
    for index in 0..40 {
        items.push(assistant(&format!("reply {index} {}", "r".repeat(600))));
        items.push(user(&format!("follow-up {index} {}", "q".repeat(300))));
    }
    let plan = plan_handoff(&items, &opts()).unwrap();
    let text = &plan.context;
    assert!(text.chars().count() <= HANDOFF_MAX_CHARS);
    assert!(text.contains("ORIGINAL TASK"));
    assert!(text.contains("earlier message(s) omitted …]"));
    assert!(text.contains("follow-up 39"));
    assert!(!text.contains("follow-up 0 "));
    let anchor = text.find("ORIGINAL TASK").unwrap();
    let omitted = text.find("omitted").unwrap();
    assert!(anchor < omitted && omitted < text.find("follow-up 39").unwrap());
    assert!(plan.preview.omitted_messages > 0);
    assert_eq!(plan.preview.user_messages, 41);
    assert_eq!(plan.preview.assistant_messages, 40);
    assert_eq!(plan.preview.context_chars, text.chars().count());
}

#[test]
fn lists_edited_files_once_ignoring_failed_and_read_only_tools() {
    let read = json!({"type": "tool_call", "id": "r", "at": 1, "call": {
        "kind": "read", "status": "completed", "locations": [{"path": "src/read.ts"}]}});
    let moved = json!({"type": "tool_call", "id": "m", "at": 1, "call": {
        "kind": "move", "status": "completed", "locations": [{"path": "src/moved.ts"}]}});
    let unchanged = json!({"type": "tool_call", "id": "x", "at": 1, "call": {
        "kind": "other", "status": "completed",
        "content": [{"type": "diff", "path": "src/same.ts", "oldText": "a", "newText": "a"}]}});
    let items = vec![
        edit("src/a.ts", "completed"),
        edit("src/a.ts", "completed"),
        edit("src/failed.ts", "failed"),
        read,
        moved,
        unchanged,
        edit("src/b.ts", "completed"),
    ];
    assert_eq!(
        collect_edited_files(&items),
        ["src/a.ts", "src/moved.ts", "src/b.ts"]
    );
    let text = summary(&items, &opts()).unwrap();
    assert!(!text.contains("Earlier conversation"));
    assert!(text.contains("- src/b.ts"));
}

#[test]
fn previous_handoff_context_is_not_carried_twice() {
    let items = vec![
        user("<handoff_context>\nold stuff\n</handoff_context>"),
        user("real question"),
    ];
    let messages = collect_handoff_messages(&items);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].text, "real question");
}

#[test]
fn preview_has_excerpts_and_file_list() {
    let long = format!("first   line\n{}", "y".repeat(400));
    let items = vec![
        user(&long),
        assistant("ok"),
        edit("a.rs", "completed"),
        assistant("final answer"),
    ];
    let preview = plan_handoff(&items, &opts()).unwrap().preview;
    let first = preview.first_user_message.unwrap();
    assert!(first.starts_with("first line yyy"));
    assert!(first.ends_with('…'));
    assert_eq!(
        preview.last_assistant_message.as_deref(),
        Some("ok final answer")
    );
    assert_eq!(preview.files, ["a.rs"]);
    assert_eq!(preview.file_count, 1);
    let json = serde_json::to_value(&HandoffPreview {
        first_user_message: None,
        ..plan_handoff(&items, &opts()).unwrap().preview
    })
    .unwrap();
    assert!(json.get("firstUserMessage").is_none());
    assert_eq!(json["fileCount"], 1);
    assert_eq!(json["fromLabel"], "Claude Code · Sonnet");
}

#[test]
fn model_label_prefers_config_options_then_legacy_models() {
    let config = json!({"configOptions": [{"category": "model", "currentValue": "opus",
        "options": [{"value": "opus", "name": "Opus 4.1"}]}]});
    assert_eq!(snapshot_model_label(&config).as_deref(), Some("Opus 4.1"));
    let raw_value = json!({"configOptions": [{"category": "model", "currentValue": "gpt-5"}]});
    assert_eq!(snapshot_model_label(&raw_value).as_deref(), Some("gpt-5"));
    let legacy = json!({"models": {"currentModelId": "m1",
        "availableModels": [{"modelId": "m1", "name": "Sonnet"}]}});
    assert_eq!(snapshot_model_label(&legacy).as_deref(), Some("Sonnet"));
    assert_eq!(snapshot_model_label(&json!({})), None);
    assert_eq!(
        engine_side_label("Claude Code", Some(&legacy)),
        "Claude Code · Sonnet"
    );
    assert_eq!(engine_side_label("Codex", None), "Codex");
}

#[test]
fn target_engine_must_be_listed_and_available() {
    let engines = vec![
        json!({"id": "codex-app-server", "label": "Codex", "available": false}),
        json!({"id": "claude", "label": "Claude Code", "available": true}),
        json!({"id": "gemini", "label": "", "available": true}),
    ];
    assert_eq!(
        pick_target_engine(&engines, " claude "),
        Some(("claude".into(), "Claude Code".into()))
    );
    // 无 label 时用 id
    assert_eq!(
        pick_target_engine(&engines, "gemini"),
        Some(("gemini".into(), "gemini".into()))
    );
    assert_eq!(pick_target_engine(&engines, "codex-app-server"), None);
    assert_eq!(pick_target_engine(&engines, "grok"), None);
    assert_eq!(pick_target_engine(&engines, ""), None);
    assert_eq!(engine_label(&engines, "claude"), "Claude Code");
    assert_eq!(engine_label(&engines, "grok"), "grok");
}
