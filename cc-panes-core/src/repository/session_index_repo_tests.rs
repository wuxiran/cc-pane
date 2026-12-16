use super::SessionIndexRepository;
use crate::models::{SessionIndexEntry, SessionIndexQuery, SessionIndexScope};
use crate::repository::Database;
use std::sync::Arc;

fn entry(id: &str, cli_tool: &str, project: &str, workspace: &str) -> SessionIndexEntry {
    SessionIndexEntry {
        session_id: id.to_string(),
        cli_tool: cli_tool.to_string(),
        file_path: format!("/sessions/{id}.jsonl"),
        cwd: project.to_string(),
        project_path_norm: project.to_string(),
        project_name: project.rsplit('/').next().unwrap_or(project).to_string(),
        workspace_name: Some(workspace.to_string()),
        first_prompt: format!("first prompt for {id}"),
        title: String::new(),
        last_summary: format!("last summary for {id}"),
        message_count: 4,
        mtime_ms: if id == "newer" { 20 } else { 10 },
        size: 512,
        source: "local".to_string(),
        wsl_distro: None,
        updated_at: "2026-07-25T00:00:00Z".to_string(),
        provider_id: None,
        provider_account_id: None,
        provider_account_name: None,
    }
}

fn repo() -> SessionIndexRepository {
    let db = Arc::new(Database::new_in_memory().expect("in-memory db"));
    SessionIndexRepository::new(db)
}

#[test]
fn get_sessions_by_ids_returns_only_requested_rows() {
    let repo = repo();
    for id in ["a", "b", "c"] {
        repo.upsert_session(&entry(id, "claude", "/workspace/alpha", "main"))
            .expect("upsert session");
    }
    let mut rows = repo
        .get_sessions_by_ids(&[
            "c".to_string(),
            " a ".to_string(),
            String::new(),
            "missing".to_string(),
        ])
        .expect("lookup");
    rows.sort_by(|left, right| left.session_id.cmp(&right.session_id));
    let ids: Vec<_> = rows.iter().map(|row| row.session_id.as_str()).collect();
    assert_eq!(ids, vec!["a", "c"]);
    assert!(repo.get_sessions_by_ids(&[]).expect("empty").is_empty());
}

#[test]
fn session_index_round_trip_and_incremental_scan_state() {
    let repo = repo();
    repo.upsert_session(&entry("older", "claude", "/workspace/alpha", "main"))
        .expect("upsert session");
    repo.upsert_scan_state("/sessions/older.jsonl", 10, 512)
        .expect("scan state");

    let rows = repo
        .list_sessions_indexed(&SessionIndexQuery::default())
        .expect("list index");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id, "older");

    let state = repo
        .get_scan_state("/sessions/older.jsonl")
        .expect("get state")
        .expect("state exists");
    assert_eq!((state.mtime_ms, state.size), (10, 512));
}

#[test]
fn session_index_query_combines_scope_search_cli_and_paging() {
    let repo = repo();
    repo.upsert_session(&entry("older", "claude", "/workspace/alpha", "main"))
        .expect("older");
    repo.upsert_session(&entry("newer", "codex", "/workspace/beta", "main"))
        .expect("newer");
    repo.upsert_session(&entry("other", "codex", "/other/gamma", "other"))
        .expect("other");

    let query = SessionIndexQuery {
        scope: SessionIndexScope::Workspace("main".to_string()),
        query: Some("summary".to_string()),
        cli_filter: Some("codex".to_string()),
        limit: 1,
        offset: 0,
    };
    let rows = repo.list_sessions_indexed(&query).expect("filtered list");
    assert_eq!(
        rows.iter()
            .map(|row| row.session_id.as_str())
            .collect::<Vec<_>>(),
        ["newer"]
    );

    let project_rows = repo
        .list_sessions_indexed(&SessionIndexQuery {
            scope: SessionIndexScope::Project("/workspace/alpha".to_string()),
            ..SessionIndexQuery::default()
        })
        .expect("project list");
    assert_eq!(project_rows[0].session_id, "older");
}

#[test]
fn algorithm_version_gate_clears_scan_states_and_index() {
    let repo = repo();
    assert!(!repo.ensure_scan_algo_version(2).expect("initial version"));
    repo.upsert_session(&entry("older", "claude", "/workspace/alpha", "main"))
        .expect("upsert session");
    repo.upsert_scan_state("/sessions/older.jsonl", 10, 512)
        .expect("scan state");

    assert!(repo.ensure_scan_algo_version(2).expect("same version"));
    assert!(!repo.ensure_scan_algo_version(3).expect("new version"));
    assert!(repo
        .list_sessions_indexed(&SessionIndexQuery::default())
        .expect("list")
        .is_empty());
    assert!(repo
        .get_scan_state("/sessions/older.jsonl")
        .expect("get state")
        .is_none());
    assert!(repo.ensure_scan_algo_version(3).expect("stored version"));
}
