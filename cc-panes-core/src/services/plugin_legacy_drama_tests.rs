use super::*;
use tempfile::TempDir;

fn schema(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE drama_projects (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, title TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE drama_episodes (id TEXT PRIMARY KEY, drama_id TEXT NOT NULL, ordinal INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL, screenplay TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE drama_shots (id TEXT PRIMARY KEY, episode_id TEXT NOT NULL, ordinal INTEGER NOT NULL DEFAULT 0,
                title TEXT NOT NULL DEFAULT '', dialogue TEXT NOT NULL DEFAULT '', prompt TEXT NOT NULL DEFAULT '',
                image_node_id TEXT, image_run_id TEXT, video_node_id TEXT, video_run_id TEXT,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL);",
    )
    .unwrap();
}

#[test]
fn exports_all_rows_once_and_keeps_tables() {
    let tmp = TempDir::new().unwrap();
    let conn = Connection::open_in_memory().unwrap();
    schema(&conn);
    assert_eq!(
        export_legacy_drama(&conn, tmp.path()).unwrap(),
        LegacyDramaExport::NothingToExport
    );
    assert!(!tmp.path().join(DRAMA_PLUGIN_ID).exists());

    conn.execute_batch(
        "INSERT INTO drama_projects VALUES ('p1','ws','剧一','desc','t0','t1');
             INSERT INTO drama_episodes VALUES ('e1','p1',2,'第一集','剧本','t0','t1');
             INSERT INTO drama_shots VALUES ('s1','e1',0,'镜头','台词','prompt',NULL,'run',NULL,NULL,'t0','t1');",
    )
    .unwrap();
    let result = export_legacy_drama(&conn, tmp.path()).unwrap();
    let LegacyDramaExport::Exported {
        path,
        projects,
        episodes,
        shots,
    } = result
    else {
        panic!("expected export, got {result:?}");
    };
    assert_eq!((projects, episodes, shots), (1, 1, 1));
    let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(json["projects"][0]["title"], "剧一");
    assert_eq!(json["projects"][0]["workspace_id"], "ws");
    assert_eq!(json["episodes"][0]["ordinal"], 2);
    assert_eq!(json["shots"][0]["image_node_id"], Value::Null);
    assert_eq!(json["shots"][0]["image_run_id"], "run");
    assert_eq!(json["shots"][0].as_object().unwrap().len(), 12);

    // 幂等：第二次不覆盖（插件导入后可能改过文件）
    fs::write(&path, "{\"kept\":true}").unwrap();
    assert_eq!(
        export_legacy_drama(&conn, tmp.path()).unwrap(),
        LegacyDramaExport::AlreadyExported
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"kept\":true}");
    // 表不动
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM drama_shots", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 1);
}

#[test]
fn missing_tables_are_nothing_to_export() {
    let tmp = TempDir::new().unwrap();
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(
        export_legacy_drama(&conn, tmp.path()).unwrap(),
        LegacyDramaExport::NothingToExport
    );
}

#[test]
fn works_against_the_real_migrated_schema() {
    let tmp = TempDir::new().unwrap();
    let db = crate::repository::Database::new_in_memory().unwrap();
    let conn = db.connection().unwrap();
    conn.execute(
        "INSERT INTO drama_projects (id, workspace_id, title, created_at, updated_at) VALUES ('p','w','t','a','b')",
        [],
    )
    .unwrap();
    let result = export_legacy_drama(&conn, tmp.path()).unwrap();
    assert!(matches!(
        result,
        LegacyDramaExport::Exported {
            projects: 1,
            episodes: 0,
            shots: 0,
            ..
        }
    ));
}
