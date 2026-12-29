use super::*;

#[test]
fn hash_ignores_object_order_but_detects_nested_config_changes() {
    let a = digest(json!({"servers":{"a":{"header":"secret","port":1},"b":2}}));
    assert_eq!(
        a,
        digest(json!({"servers":{"b":2,"a":{"port":1,"header":"secret"}}}))
    );
    assert_ne!(
        a,
        digest(json!({"servers":{"a":{"header":"secret","port":3},"b":2}}))
    );
    assert_eq!(a.len(), 64);
    assert!(!a.contains("secret"));
}

#[test]
fn launch_snapshot_is_first_writer_only_and_cannot_cross_pty() {
    use crate::repository::{Database, HistoryRepository};
    let repo = HistoryRepository::new(Arc::new(Database::new_in_memory().unwrap()));
    repo.add_with_pty_session(
        "id", "p", "/p", "pty", "claude", "local", None, None, None, None, None, None, None, None,
        None, None,
    )
    .unwrap();
    assert!(!repo.record_snapshot("id", "other", "bad").unwrap());
    assert!(repo
        .record_snapshot("id", "pty", r#"{"accountId":"original"}"#)
        .unwrap());
    assert!(repo
        .record_snapshot("id", "pty", r#"{"accountId":"replacement"}"#)
        .unwrap());
    assert_eq!(
        repo.launch_snapshot("id").unwrap().unwrap()["accountId"],
        "original"
    );
}
