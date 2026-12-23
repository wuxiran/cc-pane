use super::*;
use tempfile::tempdir;

#[test]
fn record_round_trips_through_the_session_file() {
    let dir = tempdir().unwrap();
    let record = ClaudeRateLimitRecord {
        account: "/home/u/.claude-work".to_string(),
        observed_at: 1_700_000_000_000,
        rate_limits: serde_json::json!({ "five_hour": { "used_percentage": 23.5 } }),
    };

    write_record(dir.path(), "pty-1", &record).unwrap();

    let path = record_path(dir.path(), "pty-1").unwrap();
    assert!(path.starts_with(record_dir(dir.path())));
    assert_eq!(read_record(&path), Some(record));
}

#[test]
fn session_ids_that_could_escape_the_directory_are_rejected() {
    let dir = tempdir().unwrap();
    for bad in ["", "../x", "a/b", "a\\b", "a.json"] {
        assert_eq!(record_path(dir.path(), bad), None, "{bad}");
    }
    assert!(record_path(dir.path(), "6f1c0b9e-1d2a-4f00-9a7b-3c2d1e0f9a8b").is_some());
}
