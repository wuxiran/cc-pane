use super::*;

#[test]
fn transcript_worker_preserves_typed_errors() {
    let result = tauri::async_runtime::block_on(read_on_worker(|| {
        ReadAgentTranscriptResult::err(AgentTranscriptErrorCode::NotFound, "missing")
    }));
    assert_eq!(result.error_code, Some(AgentTranscriptErrorCode::NotFound));
    assert_eq!(result.error_message.as_deref(), Some("missing"));
}

#[test]
fn transcript_worker_contains_parser_panic() {
    let result = tauri::async_runtime::block_on(read_on_worker(|| {
        panic!("synthetic private transcript payload")
    }));
    assert_eq!(
        result.error_code,
        Some(AgentTranscriptErrorCode::ParseError)
    );
    assert!(result.messages.is_empty());
    assert!(!result.error_message.unwrap().contains("private"));
}
