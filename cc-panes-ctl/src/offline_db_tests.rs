use super::*;

fn create_test_db() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let conn = Connection::open(dir.path().join("data.db")).expect("db");
    conn.execute_batch(&format!(
        "PRAGMA user_version = 0;
             CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY);
             INSERT INTO schema_migrations(version) VALUES ({EXPECTED_SCHEMA_VERSION});
             CREATE TABLE task_bindings(
               id TEXT PRIMARY KEY, title TEXT NOT NULL, prompt TEXT, session_id TEXT, todo_id TEXT,
               project_path TEXT NOT NULL, workspace_name TEXT, cli_tool TEXT NOT NULL,
               status TEXT NOT NULL, progress INTEGER NOT NULL, completion_summary TEXT,
               exit_code INTEGER, sort_order INTEGER NOT NULL, created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL, role TEXT NOT NULL, parent_id TEXT, plan_path TEXT,
               normalized_plan_path TEXT, pane_id TEXT, tab_id TEXT, resume_id TEXT, metadata TEXT
             );"
    ))
    .expect("schema");
    conn.execute(
        "INSERT INTO task_bindings(
               id,title,project_path,cli_tool,status,progress,sort_order,created_at,updated_at,role
             ) VALUES ('leader-1','Leader','/project','codex','pending',0,0,'t0','t0','leader')",
        [],
    )
    .expect("leader");
    conn.execute(
        "INSERT INTO task_bindings(
               id,title,parent_id,project_path,cli_tool,status,progress,sort_order,created_at,updated_at,role
             ) VALUES ('worker-1','Worker','leader-1','/project','codex','running',20,1,'t0','t0','worker')",
        [],
    )
    .expect("binding");
    dir
}

#[test]
fn offline_close_uses_whitelist_and_verifies_result() {
    let dir = create_test_db();
    let result = close_binding(
        &dir.path().join("data.db"),
        &OfflineCloseRequest {
            id: "worker-1".to_string(),
            status: "completed".to_string(),
            progress: 100,
            completion_summary: Some("done".to_string()),
            exit_code: Some(0),
        },
    )
    .expect("close");
    assert_eq!(result["binding"]["status"], "completed");
    assert_eq!(result["limited"], true);
}

#[test]
fn rejects_schema_version_drift() {
    let dir = create_test_db();
    let conn = Connection::open(dir.path().join("data.db")).expect("db");
    conn.execute("UPDATE schema_migrations SET version = 24", [])
        .expect("version");
    drop(conn);
    let error = list_bindings(&dir.path().join("data.db")).unwrap_err();
    assert!(error.to_string().contains("schema version=24"));
}

#[test]
fn offline_reconcile_marks_only_missing_active_sessions_failed() {
    let dir = create_test_db();
    let result = reconcile_bindings(
        &dir.path().join("data.db"),
        Some("leader-1"),
        None,
        &HashSet::new(),
    )
    .expect("reconcile");
    assert_eq!(result["updatedIds"], json!(["worker-1"]));
    let bindings = list_bindings(&dir.path().join("data.db")).expect("list");
    let worker = bindings["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|binding| binding["id"] == "worker-1")
        .unwrap();
    assert_eq!(worker["status"], "failed");
    assert_eq!(result["limited"], true);
}
