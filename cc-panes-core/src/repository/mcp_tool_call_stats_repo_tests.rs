use super::*;

fn setup() -> (Arc<Database>, McpToolCallStatsRepository) {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    let repo = McpToolCallStatsRepository::new(db.clone());
    (db, repo)
}

#[test]
fn record_call_inserts_then_increments() {
    let (_db, repo) = setup();
    repo.record_call("launch_task").expect("first call");
    repo.record_call("launch_task").expect("second call");
    repo.record_call("list_sessions").expect("other tool");

    let (count, _) = repo.get("launch_task").expect("query").expect("row exists");
    assert_eq!(count, 2, "UPSERT should increment, not replace");

    let (other_count, _) = repo
        .get("list_sessions")
        .expect("query")
        .expect("row exists");
    assert_eq!(other_count, 1, "counters are per tool_name");
}

#[test]
fn record_call_refreshes_last_called_at() {
    let (db, repo) = setup();
    repo.record_call("wait_for_session").expect("first call");

    // 回拨时间戳后再计一次，验证 last_called_at 确实被刷新
    let stale = "2000-01-01T00:00:00+00:00";
    db.connection()
        .expect("conn")
        .execute(
            "UPDATE mcp_tool_call_stats SET last_called_at = ?1 WHERE tool_name = ?2",
            params![stale, "wait_for_session"],
        )
        .expect("backdate");

    repo.record_call("wait_for_session").expect("second call");
    let (count, last_called_at) = repo
        .get("wait_for_session")
        .expect("query")
        .expect("row exists");
    assert_eq!(count, 2);
    assert_ne!(
        last_called_at, stale,
        "last_called_at should be refreshed on every call"
    );
}

#[test]
fn get_unknown_tool_returns_none() {
    let (_db, repo) = setup();
    assert!(repo.get("never_called").expect("query").is_none());
}
