use super::*;
use std::io::Write;
use tempfile::tempdir;

#[test]
fn encode_uri_component_matches_js_windows_path() {
    assert_eq!(
        encode_uri_component(r"I:\vms-workspace"),
        "I%3A%5Cvms-workspace"
    );
}

#[test]
fn rejects_unsafe_session_ids() {
    assert!(!is_safe_grok_session_id("../escape"));
    assert!(!is_safe_grok_session_id("a/b"));
    assert!(is_safe_grok_session_id(
        "40675d34-0812-4b7f-8b42-08e017efaf46"
    ));
}

#[test]
fn resolve_with_cwd_finds_chat_history() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let encoded = encode_uri_component(r"I:\vms-workspace");
    let sess = sessions
        .join(&encoded)
        .join("40675d34-0812-4b7f-8b42-08e017efaf46");
    fs::create_dir_all(&sess).unwrap();
    let history = sess.join(GROK_CHAT_HISTORY_FILE);
    fs::write(&history, "{}\n").unwrap();

    let found = resolve_grok_chat_history_path_sync(
        "40675d34-0812-4b7f-8b42-08e017efaf46",
        Some(r"I:\vms-workspace"),
        Some(&sessions),
    );
    assert_eq!(found.as_deref(), Some(history.as_path()));
}

#[test]
fn scan_finds_session_without_cwd() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let group = sessions.join("some-group");
    let sid = "sess-scan-1";
    let sess = group.join(sid);
    fs::create_dir_all(&sess).unwrap();
    let history = sess.join(GROK_CHAT_HISTORY_FILE);
    fs::write(&history, "{}\n").unwrap();

    let found = find_grok_chat_history_by_session_id(&sessions, sid, 100);
    assert_eq!(found.as_deref(), Some(history.as_path()));
}

#[test]
fn decode_skips_bootstrap_user_info() {
    let line = r#"{"type":"user","id":"u1","content":"<user_info>\nOS: windows\n</user_info>"}"#;
    assert!(decode_grok_transcript_line(line, "L0").is_none());
}

#[test]
fn decode_user_query_and_assistant() {
    let user = r#"{"type":"user","id":"u2","content":"<user_query>\nhello plan\n</user_query>"}"#;
    let msg = decode_grok_transcript_line(user, "L1").expect("user");
    assert_eq!(msg.role, TranscriptRole::User);
    assert_eq!(msg.text, "hello plan");

    let asst = r#"{"type":"assistant","id":"a1","content":[{"type":"text","text":"world"}]}"#;
    let msg = decode_grok_transcript_line(asst, "L2").expect("asst");
    assert_eq!(msg.role, TranscriptRole::Assistant);
    assert_eq!(msg.text, "world");
}

#[test]
fn tool_preview_truncates_at_utf8_boundaries() {
    for (content, expected) in [
        ("a".repeat(4_001), "a".repeat(4_000)),
        ("中".repeat(1_400), "中".repeat(1_333)),
        (format!("{}🙂tail", "a".repeat(3_998)), "a".repeat(3_998)),
        (format!("{}中tail", "a".repeat(3_999)), "a".repeat(3_999)),
    ] {
        for is_error in [false, true] {
            let line = serde_json::json!({
                "type": "tool_result", "content": content, "is_error": is_error
            });
            let msg = decode_grok_transcript_line(&line.to_string(), "L0").unwrap();
            let prefix = if is_error { "[error] " } else { "" };
            assert_eq!(msg.role, TranscriptRole::Tool);
            assert_eq!(msg.text, format!("{prefix}{expected}\n…"));
        }
    }
}

#[test]
fn tool_preview_preserves_exact_limit_and_short_unicode() {
    for content in ["a".repeat(4_000), "🙂".repeat(1_000), "中文🙂".into()] {
        let line = serde_json::json!({ "type": "tool_result", "output": content });
        let msg = decode_grok_transcript_line(&line.to_string(), "L0").unwrap();
        assert_eq!(msg.text, content);
    }
}

#[test]
fn read_file_applies_pagination_window_via_caller() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(GROK_CHAT_HISTORY_FILE);
    let mut f = fs::File::create(&path).unwrap();
    writeln!(
        f,
        r#"{{"type":"user","id":"1","content":"<user_query>one</user_query>"}}"#
    )
    .unwrap();
    writeln!(f, r#"{{"type":"assistant","id":"2","content":"two"}}"#).unwrap();
    let msgs = read_grok_transcript_messages(&path).unwrap();
    assert_eq!(msgs.len(), 2);
}
