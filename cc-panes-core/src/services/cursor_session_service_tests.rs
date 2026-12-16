use super::*;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

fn test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn write_chat(root: &Path, project_hash: &str, chat_id: &str, meta: &str) {
    let dir = root.join(project_hash).join(chat_id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("meta.json"), meta).unwrap();
}

#[test]
fn list_sessions_filters_by_cwd_and_sorts() {
    let _guard = test_lock().lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("chats");
    write_chat(
        &root,
        "hash-a",
        "chat-new",
        r#"{"schemaVersion":1,"createdAtMs":2000000,"updatedAtMs":3000000,"hasConversation":true,"cwd":"D:\\work\\demo","title":"Newer"}"#,
    );
    write_chat(
        &root,
        "hash-a",
        "chat-old",
        r#"{"schemaVersion":1,"createdAtMs":1000000,"updatedAtMs":1500000,"hasConversation":true,"cwd":"D:/work/demo","title":"Older"}"#,
    );
    write_chat(
        &root,
        "hash-b",
        "chat-other",
        r#"{"schemaVersion":1,"createdAtMs":4000000,"updatedAtMs":5000000,"hasConversation":true,"cwd":"D:\\other","title":"Other"}"#,
    );

    let mut all = collect_all(&root);
    all.retain(|s| paths_equal_loose(&s.project_path, r"D:\work\demo"));
    all.sort_by_key(|s| std::cmp::Reverse(s.modified_at));
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, "chat-new");
    assert_eq!(all[0].description, "Newer");
    assert_eq!(all[0].modified_at, 3000);
    assert_eq!(all[1].id, "chat-old");
}

#[test]
fn detect_session_after_picks_newest_matching_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("chats");
    // after = 2500ms epoch → only chat-new qualifies
    write_chat(
        &root,
        "h",
        "chat-old",
        r#"{"schemaVersion":1,"createdAtMs":1000,"updatedAtMs":1000,"cwd":"D:\\work\\demo"}"#,
    );
    write_chat(
        &root,
        "h",
        "chat-new",
        r#"{"schemaVersion":1,"createdAtMs":5000,"updatedAtMs":6000,"cwd":"D:\\work\\demo"}"#,
    );
    let after = SystemTime::UNIX_EPOCH + Duration::from_millis(2500);
    let id = detect_in_sessions(&collect_all(&root), r"D:\work\demo", after)
        .unwrap()
        .expect("should find chat-new");
    assert_eq!(id, "chat-new");
}

#[test]
fn paths_equal_loose_handles_separators() {
    assert!(paths_equal_loose(r"D:\a\b", "D:/a/b"));
    assert!(!paths_equal_loose(r"D:\a\b", r"D:\a\c"));
}

#[test]
fn parse_serialized_sessions_round_trip() {
    let line = r#"{"id":"abc","project_path":"/tmp/p","modified_at":10,"file_path":"/x","description":"t","created_at_ms":10000}"#;
    let sessions = parse_serialized_sessions(line).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "abc");
    assert_eq!(sessions[0].created_at_ms, Some(10000));
}
