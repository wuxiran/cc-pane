use super::*;
use tempfile::tempdir;

#[test]
fn claude_keeps_conversation_and_drops_injected_lines() {
    let body = [
        r#"{"type":"user","uuid":"u1","timestamp":"2026-11-02T10:00:00Z","message":{"content":"你好"}}"#,
        r#"{"type":"user","uuid":"u2","isMeta":true,"message":{"content":"meta"}}"#,
        r#"{"type":"user","uuid":"u3","message":{"content":"<system-reminder>x</system-reminder>"}}"#,
        r#"{"type":"assistant","uuid":"a0","isSidechain":true,"message":{"content":[{"type":"text","text":"sub"}]}}"#,
        r#"{"type":"assistant","uuid":"a1","message":{"content":[{"type":"thinking","thinking":"想"},{"type":"text","text":"答"},{"type":"tool_use","name":"Bash","input":{"command":"ls"}}]}}"#,
        r#"{"type":"user","uuid":"u4","message":{"content":[{"type":"tool_result","content":[{"type":"text","text":"out"}]}]}}"#,
        r#"{"type":"mode","sessionId":"s"}"#,
        "not json",
    ];
    let messages: Vec<_> = body
        .iter()
        .enumerate()
        .flat_map(|(index, line)| decode_claude_line(line, index))
        .collect();
    let shape: Vec<_> = messages
        .iter()
        .map(|m| (m.role, m.text.as_str(), m.tool_name.as_deref()))
        .collect();
    assert_eq!(
        shape,
        vec![
            (TranscriptRole::User, "你好", None),
            (TranscriptRole::Reasoning, "想", None),
            (TranscriptRole::Assistant, "答", None),
            (TranscriptRole::Tool, r#"{"command":"ls"}"#, Some("Bash")),
            (TranscriptRole::Tool, "out", None),
        ]
    );
    assert_eq!(messages[0].id, "u1:0");
    assert_eq!(messages[0].timestamp_ms, Some(1_793_613_600_000));
}

#[test]
fn claude_block_ids_stay_unique_within_a_line() {
    let raw = r#"{"type":"assistant","uuid":"a","message":{"content":[{"type":"text","text":"1"},{"type":"text","text":"2"}]}}"#;
    let ids: Vec<_> = decode_claude_line(raw, 0)
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, vec!["a:0", "a:1"]);
}

#[test]
fn codex_reads_response_items_only() {
    let body = [
        r#"{"type":"session_meta","payload":{"id":"x"}}"#,
        r#"{"type":"event_msg","payload":{"type":"agent_message","message":"重复"}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"dev"}]}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x"}]}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"问"}]}}"#,
        r#"{"type":"response_item","payload":{"type":"reasoning","summary":[{"type":"summary_text","text":"想"}]}}"#,
        r#"{"type":"response_item","payload":{"type":"reasoning","summary":[]}}"#,
        r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{}"}}"#,
        r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","output":"ok"}}"#,
        r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"答"}]}}"#,
    ];
    let shape: Vec<_> = body
        .iter()
        .enumerate()
        .filter_map(|(index, line)| decode_codex_line(line, index))
        .map(|m| (m.role, m.text, m.tool_name))
        .collect();
    assert_eq!(
        shape,
        vec![
            (TranscriptRole::User, "问".to_string(), None),
            (TranscriptRole::Reasoning, "想".to_string(), None),
            (
                TranscriptRole::Tool,
                "{}".to_string(),
                Some("shell".to_string())
            ),
            (TranscriptRole::Tool, "ok".to_string(), None),
            (TranscriptRole::Assistant, "答".to_string(), None),
        ]
    );
}

#[test]
fn tool_text_is_truncated_on_char_boundaries() {
    let long = "汉".repeat(MAX_TOOL_TEXT_CHARS + 5);
    let cut = truncate_tool_text(&long);
    assert_eq!(cut.chars().count(), MAX_TOOL_TEXT_CHARS + 1);
    assert!(cut.ends_with('…'));
}

#[test]
fn finds_session_files_by_exact_id() {
    let dir = tempdir().unwrap();
    let project = dir.path().join("claude/-work");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("abc.jsonl"), "").unwrap();
    fs::write(project.join("abcd.jsonl"), "").unwrap();
    let roots = [dir.path().join("missing"), dir.path().join("claude")];
    assert_eq!(
        find_claude_file("abc", roots.iter().map(PathBuf::as_path)),
        Some(project.join("abc.jsonl"))
    );
    assert_eq!(
        find_claude_file("ab", roots.iter().map(PathBuf::as_path)),
        None
    );

    let day = dir.path().join("codex/2026/11/02");
    fs::create_dir_all(&day).unwrap();
    let rollout = day.join("rollout-2026-11-02T10-00-00-abc.jsonl");
    fs::write(&rollout, "").unwrap();
    let roots = [dir.path().join("codex")];
    assert_eq!(
        find_codex_file("abc", roots.iter().map(PathBuf::as_path)),
        Some(rollout)
    );
    assert_eq!(
        find_codex_file("bc", roots.iter().map(PathBuf::as_path)),
        None
    );
}
