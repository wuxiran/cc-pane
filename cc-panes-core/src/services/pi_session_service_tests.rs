use super::{read_latest_context_usage, read_session_metadata, read_session_usage};
use std::fs;
use tempfile::NamedTempFile;

fn write(content: &str) -> std::path::PathBuf {
    let temp = NamedTempFile::new().expect("temp file");
    let (_, path) = temp.keep().expect("persist temp file");
    fs::write(&path, content).expect("write fixture");
    path
}

#[test]
fn reads_pi_header_without_using_the_file_name() {
    let path = write(concat!(
        "\n",
        r#"{"type":"session","id":"pi-session-7","timestamp":"2026-08-18T00:00:00Z","cwd":"/workspace/pi"}"#,
        "\n"
    ));

    let metadata = read_session_metadata(&path).expect("Pi header");
    assert_eq!(metadata.session_id, "pi-session-7");
    assert_eq!(metadata.cwd, "/workspace/pi");
    assert_eq!(metadata.timestamp.as_deref(), Some("2026-08-18T00:00:00Z"));
}

#[test]
fn reads_usage_from_assistant_and_summary_entries_once() {
    let path = write(concat!(
        r#"{"type":"session","id":"pi-1","cwd":"/workspace/pi"}"#,
        "\n",
        r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-08-18T00:00:00Z","message":{"role":"assistant","usage":{"input":10,"output":3,"cacheRead":4,"cacheWrite":5}}}"#,
        "\n",
        r#"{"type":"compaction","id":"c1","parentId":"a1","timestamp":"2026-08-18T00:01:00Z","usage":{"input":2,"output":1,"cacheRead":0,"cacheWrite":1}}"#,
        "\n",
        r#"{"type":"message","id":"a1","parentId":null,"timestamp":"2026-08-18T00:02:00Z","message":{"role":"assistant","usage":{"input":99,"output":99,"cacheRead":99,"cacheWrite":99}}}"#,
        "\n"
    ));

    let (entries, _) = read_session_usage(&path, 0).expect("Pi usage");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].token_input, 10);
    assert_eq!(entries[0].token_output, 3);
    assert_eq!(entries[0].token_cache_read, 4);
    assert_eq!(entries[0].token_cache_creation, 5);
    assert_eq!(entries[1].token_input, 2);
    assert_eq!(entries[1].token_cache_creation, 1);
}

#[test]
fn reads_the_latest_assistant_context_usage() {
    let path = write(concat!(
        r#"{"type":"message","id":"u1","parentId":null,"message":{"role":"user","content":"hello"}}"#,
        "\n",
        r#"{"type":"message","id":"a1","parentId":"u1","message":{"role":"assistant","model":"requested","responseModel":"resolved","usage":{"input":50,"output":7,"cacheRead":4,"cacheWrite":6}}}"#,
        "\n"
    ));

    let (latest, _) = read_latest_context_usage(&path, 0).expect("context usage");
    let latest = latest.expect("assistant context usage");
    assert_eq!(latest.usage.token_input, 50);
    assert_eq!(latest.usage.token_cache_read, 4);
    assert_eq!(latest.usage.token_cache_creation, 6);
    assert_eq!(latest.model.as_deref(), Some("resolved"));
}
