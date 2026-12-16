use super::*;

#[test]
fn gemini_normalizes_cached_input_and_reasoning_output() {
    let path = tempfile::NamedTempFile::new().expect("temp file");
    fs::write(
        path.path(),
        r#"{"messages":[{"type":"gemini","timestamp":"2026-08-08T00:00:00Z","tokens":{"input":100,"cached":40,"output":5,"thoughts":7}}]}"#,
    )
    .expect("write fixture");
    let entries = read_gemini_session_usage(path.path()).expect("read usage");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].token_input, 60);
    assert_eq!(entries[0].token_cache_read, 40);
    assert_eq!(entries[0].token_output, 12);
}

#[test]
fn grok_keeps_latest_turn_snapshot() {
    let path = tempfile::NamedTempFile::new().expect("temp file");
    fs::write(
        path.path(),
        concat!(
            r#"{"timestamp":1700000000,"method":"_x.ai/session/update","params":{"update":{"sessionUpdate":"turn_completed","prompt_id":"p1","usage":{"modelUsage":{"grok":{"inputTokens":100,"cachedReadTokens":20,"outputTokens":3}}}}}}"#,
            "\n",
            r#"{"timestamp":1700000001,"method":"_x.ai/session/update","params":{"update":{"sessionUpdate":"turn_completed","prompt_id":"p1","usage":{"modelUsage":{"grok":{"inputTokens":140,"cachedReadTokens":40,"outputTokens":4}}}}}}"#,
        ),
    )
    .expect("write fixture");
    let entries = read_grok_session_usage(path.path()).expect("read usage");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].token_input, 100);
    assert_eq!(entries[0].token_cache_read, 40);
    assert_eq!(entries[0].token_output, 4);
}
