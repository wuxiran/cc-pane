use super::super::LATEST_SCHEMA_VERSION;
use super::*;
use tempfile::TempDir;

/// 迁到最新的文件库，再删掉最新一行迁移记录，模拟「桌面还没升级完」的旧库。
fn older_db() -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("data.db");
    Database::new(path.clone())
        .expect("desktop db")
        .connection()
        .expect("conn")
        .execute(
            "DELETE FROM schema_migrations WHERE version = ?1",
            [LATEST_SCHEMA_VERSION],
        )
        .expect("trim");
    (dir, path)
}

fn max_version(path: &Path) -> i64 {
    Connection::open(path)
        .expect("inspect")
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .expect("version")
}

#[test]
fn companion_open_never_migrates_and_starts_query_only() {
    let (_dir, path) = older_db();
    let db = Database::open_companion(&path).expect("open");
    assert_eq!(
        max_version(&path),
        LATEST_SCHEMA_VERSION - 1,
        "no migration"
    );
    assert_eq!(
        db.read_schema_version().expect("version"),
        LATEST_SCHEMA_VERSION - 1
    );
    assert!(db.query_only().expect("query_only"));
    let insert = db.connection().expect("conn").execute(
        "INSERT INTO schema_migrations (version, description) VALUES (999, 'x')",
        [],
    );
    assert!(insert.is_err(), "query_only must reject writes");
    assert_eq!(max_version(&path), LATEST_SCHEMA_VERSION - 1);
    assert!(db.follower_status().is_none(), "not a follower");
}

#[test]
fn companion_set_query_only_round_trips() {
    let (_dir, path) = older_db();
    let db = Database::open_companion(&path).expect("open");
    db.set_query_only(false).expect("writable");
    assert!(!db.query_only().expect("query_only"));
    db.connection()
        .expect("conn")
        .execute(
            "INSERT INTO schema_migrations (version, description) VALUES (999, 'x')",
            [],
        )
        .expect("write after release");
    db.set_query_only(true).expect("read only again");
    assert!(db.query_only().expect("query_only"));
    assert!(db
        .connection()
        .expect("conn")
        .execute("DELETE FROM schema_migrations WHERE version = 999", [])
        .is_err());
}

#[test]
fn companion_open_reports_the_real_main_file() {
    let (_dir, path) = older_db();
    let db = Database::open_companion(&path).expect("open");
    let file = db.main_database_file().expect("list").expect("file");
    assert_eq!(
        std::fs::canonicalize(file).expect("canon"),
        std::fs::canonicalize(&path).expect("canon")
    );
    let memory = Database::new_fallback().expect("memory");
    assert_eq!(memory.main_database_file().expect("list"), None);
}

#[test]
fn companion_open_rejects_memory_relative_missing_and_empty_paths() {
    let dir = TempDir::new().expect("temp dir");
    for path in [
        PathBuf::from(":memory:"),
        PathBuf::from("file::memory:?cache=shared"),
        PathBuf::from("data.db"),
        // 相对路径即使在 cwd 下真实存在也拒绝（测试的 cwd 是 crate 根目录）。
        PathBuf::from("Cargo.toml"),
        dir.path().join("missing.db"),
        dir.path().join(":memory:"),
        dir.path().to_path_buf(),
    ] {
        let error = Database::open_companion(&path)
            .err()
            .unwrap_or_else(|| panic!("{} must be rejected", path.display()));
        assert_eq!(
            error.code(),
            Some("DB_COMPANION_PATH"),
            "{}",
            path.display()
        );
    }
    let empty = dir.path().join("empty.db");
    std::fs::write(&empty, b"").expect("empty");
    assert_eq!(
        Database::open_companion(&empty)
            .err()
            .and_then(|e| e.code().map(str::to_string)),
        Some("DB_COMPANION_PATH".to_string())
    );
    assert_eq!(std::fs::metadata(&empty).expect("meta").len(), 0);
    assert!(
        !dir.path().join("missing.db").exists(),
        "never creates the file"
    );
}

#[test]
fn companion_open_does_not_resolve_uri_filenames() {
    // 一个真实存在、名字长得像 URI 的文件：不带 SQLITE_OPEN_URI 时按普通文件名打开，
    // 不会变成内存库。
    let dir = TempDir::new().expect("temp dir");
    let weird = dir.path().join("file:data.db");
    Database::new(weird.clone()).expect("seed");
    let db = Database::open_companion(&weird).expect("open");
    assert!(db.main_database_file().expect("list").is_some());
}

#[test]
fn follower_refuses_set_query_only() {
    let (_dir, path) = older_db();
    let follower = Database::open_follower_with(
        &path,
        super::super::FollowerOptions {
            window: 1..=LATEST_SCHEMA_VERSION,
            when_older: super::super::WhenOlder::Reject,
            platform: super::super::HostPlatform::default(),
        },
    )
    .expect("follower");
    let error = follower
        .database
        .set_query_only(false)
        .expect_err("follower has no raw connection");
    assert_eq!(error.code(), Some("DB_FOLLOWER_RAW_CONNECTION"));
}
