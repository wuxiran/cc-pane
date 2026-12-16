use super::{parse_pi_session_transcript_with_limits, PiTranscriptLimits};
use std::fs;
use tempfile::tempdir;

fn limits() -> PiTranscriptLimits {
    PiTranscriptLimits {
        max_file_bytes: 4 * 1024,
        max_lines: 10,
        max_line_bytes: 256,
        max_entries: 10,
    }
}

#[test]
fn claude_titles_prefer_manual_name_then_latest_ai_title() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("abc.jsonl");
    std::fs::write(
        &path,
        concat!(
            "{\"type\":\"user\",\"cwd\":\"/w\",\"message\":{\"role\":\"user\",\"content\":\"帮我做个空白的授权委托书\"}}\n",
            "{\"type\":\"ai-title\",\"aiTitle\":\"旧标题\"}\n",
            "{\"type\":\"ai-title\",\"aiTitle\":\"起草授权委托书\"}\n",
        ),
    )
    .unwrap();
    let parsed = super::parse_claude_transcript(&path).unwrap();
    assert_eq!(parsed.title, "起草授权委托书");
    assert_eq!(parsed.first_prompt, "帮我做个空白的授权委托书");

    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{\"type\":\"agent-name\",\"agentName\":\"我的命名\"}\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(
        super::parse_claude_transcript(&path).unwrap().title,
        "我的命名"
    );

    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{\"type\":\"custom-title\",\"customTitle\":\"手动改名\"}\n");
    text.push_str("{\"type\":\"agent-name\",\"agentName\":\"之后的命名\"}\n");
    std::fs::write(&path, text).unwrap();
    assert_eq!(
        super::parse_claude_transcript(&path).unwrap().title,
        "手动改名"
    );
}

#[test]
fn pi_parser_skips_an_oversized_record_without_losing_later_entries() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("bounded-pi.jsonl");
    let header = serde_json::json!({
        "type": "session",
        "id": "bounded-pi",
        "cwd": "/workspace/pi",
    });
    let oversized = serde_json::json!({
        "type": "message",
        "id": "oversized-user",
        "message": {"role": "user", "content": "x".repeat(512)},
    });
    let assistant = serde_json::json!({
        "type": "message",
        "id": "assistant",
        "parentId": "oversized-user",
        "message": {"role": "assistant", "content": "Done"},
    });
    fs::write(&path, format!("{header}\n{oversized}\n{assistant}\n")).expect("write Pi transcript");

    let parsed = parse_pi_session_transcript_with_limits(&path, limits())
        .expect("parse bounded Pi transcript");
    assert_eq!(parsed.session_id, "bounded-pi");
    assert_eq!(parsed.first_prompt, "");
    assert_eq!(parsed.last_summary, "Done");
    assert_eq!(parsed.message_count, 1);
}

#[test]
fn pi_parser_rejects_file_line_and_entry_limits() {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("limits-pi.jsonl");
    let header = r#"{"type":"session","id":"limited-pi","cwd":"/workspace/pi"}"#;
    let first = r#"{"type":"message","id":"first","message":{"role":"user","content":"one"}}"#;
    let second = r#"{"type":"message","id":"second","parentId":"first","message":{"role":"assistant","content":"two"}}"#;
    fs::write(&path, format!("{header}\n{first}\n{second}\n")).expect("write Pi transcript");

    let file_error = parse_pi_session_transcript_with_limits(
        &path,
        PiTranscriptLimits {
            max_file_bytes: 1,
            ..limits()
        },
    )
    .expect_err("small file limit must reject transcript");
    assert!(file_error.contains("byte indexing limit"));

    let line_error = parse_pi_session_transcript_with_limits(
        &path,
        PiTranscriptLimits {
            max_lines: 1,
            ..limits()
        },
    )
    .expect_err("small line limit must reject transcript");
    assert!(line_error.contains("line indexing limit"));

    let entry_error = parse_pi_session_transcript_with_limits(
        &path,
        PiTranscriptLimits {
            max_entries: 1,
            ..limits()
        },
    )
    .expect_err("small entry limit must reject transcript");
    assert!(entry_error.contains("entry indexing limit"));
}
