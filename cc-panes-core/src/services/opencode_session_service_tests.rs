use super::*;
use chrono::Utc;
use rusqlite::Connection;
use tempfile::NamedTempFile;

fn create_db() -> NamedTempFile {
    let file = NamedTempFile::new().unwrap();
    let conn = Connection::open(file.path()).unwrap();
    conn.execute_batch(
        r#"
            CREATE TABLE project (
                id TEXT PRIMARY KEY,
                worktree TEXT NOT NULL
            );
            CREATE TABLE session (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                title TEXT NOT NULL,
                directory TEXT NOT NULL,
                time_updated INTEGER NOT NULL,
                time_archived INTEGER
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            "#,
    )
    .unwrap();
    conn.execute(
        "INSERT INTO project (id, worktree) VALUES (?1, ?2)",
        ("proj-1", "/repo/project"),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session (id, project_id, title, directory, time_updated, time_archived)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
        (
            "ses_1",
            "proj-1",
            "Title fallback",
            "/repo/project",
            1_785_000_000_000_i64,
        ),
    )
    .unwrap();
    conn.execute(
        "INSERT INTO part (id, session_id, time_created, data) VALUES (?1, ?2, ?3, ?4)",
        (
            "prt_1",
            "ses_1",
            1_i64,
            r#"{"type":"text","text":"implement opencode resume support"}"#,
        ),
    )
    .unwrap();
    drop(conn);
    file
}

fn set_project_path(db: &NamedTempFile, path: &str) {
    let conn = Connection::open(db.path()).unwrap();
    conn.execute(
        "UPDATE project SET worktree = ?1 WHERE id = 'proj-1'",
        [path],
    )
    .unwrap();
}

fn insert_distractor_sessions(db: &NamedTempFile, count: usize) {
    let mut conn = Connection::open(db.path()).unwrap();
    let transaction = conn.transaction().unwrap();
    transaction
        .execute(
            "INSERT INTO project (id, worktree) VALUES (?1, ?2)",
            ("proj-other", "/repo/other"),
        )
        .unwrap();
    for index in 0..count {
        transaction
            .execute(
                "INSERT INTO session (
                        id, project_id, title, directory, time_updated, time_archived
                     ) VALUES (?1, ?2, ?3, ?4, ?5, NULL)",
                params![
                    format!("other-{index}"),
                    "proj-other",
                    "Other project",
                    "/repo/other",
                    1_785_000_000_001_i64 + index as i64,
                ],
            )
            .unwrap();
    }
    transaction.commit().unwrap();
}

#[test]
fn list_all_sessions_reads_opencode_sqlite() {
    let db = create_db();

    let sessions = list_all_sessions_from_db(db.path(), 10).unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "ses_1");
    assert_eq!(sessions[0].project_path, "/repo/project");
    assert_eq!(sessions[0].modified_at, 1_785_000_000);
    assert_eq!(sessions[0].description, "implement opencode resume support");
}

#[test]
fn list_sessions_filters_before_applying_limit() {
    let db = create_db();
    insert_distractor_sessions(&db, 5);

    let sessions = list_sessions_from_db(db.path(), "/repo/project", 1).unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "ses_1");
}

#[test]
fn list_sessions_matches_windows_drive_case_insensitively() {
    let db = create_db();
    set_project_path(&db, "/mnt/d/Repo/Project");

    let sessions = list_sessions_from_db(db.path(), "D:\\repo\\project", 10).unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "ses_1");
}

#[test]
fn list_sessions_matches_wsl_unc_registered_path() {
    let db = create_db();
    set_project_path(&db, "/mnt/d/04_workspace_rust/cc-book");

    let sessions = list_sessions_from_db(
        db.path(),
        "\\\\wsl.localhost\\Ubuntu\\mnt\\d\\04_workspace_rust\\cc-book",
        10,
    )
    .unwrap();

    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "ses_1");
}

#[test]
fn list_sessions_keeps_posix_paths_case_sensitive() {
    let db = create_db();
    set_project_path(&db, "/home/dev/Repo");

    let exact = list_sessions_from_db(db.path(), "/home/dev/Repo", 10).unwrap();
    let different_case = list_sessions_from_db(db.path(), "/home/dev/repo", 10).unwrap();

    assert_eq!(exact.len(), 1);
    assert!(different_case.is_empty());
}

#[test]
fn detect_session_filters_project_before_limit() {
    let db = create_db();
    insert_distractor_sessions(&db, 501);

    let after = chrono::DateTime::<Utc>::from_timestamp(1_784_999_999, 0).unwrap();
    let got = detect_session_from_db(db.path(), &["/repo/project"], after).unwrap();

    assert_eq!(got, Some("ses_1".to_string()));
}

#[test]
fn sqlite_limit_never_wraps_negative() {
    assert_eq!(
        sqlite_limit(usize::MAX),
        i64::try_from(usize::MAX).unwrap_or(i64::MAX)
    );
    assert!(sqlite_limit(usize::MAX) >= 0);
}
