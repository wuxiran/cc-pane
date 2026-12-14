//! follower 的写入保证与并发升级（Codex 审阅第 3、4、8 条）。
//!
//! 夹具都用「真的停在旧版本」的库：`Database::run_migrations_to` 只跑到指定版本，
//! 表结构就是那个版本的，而不是最新结构改个版本号。

use super::*;
use tempfile::TempDir;

/// 真的只迁到 `version` 的库。`wal = false` 时保持回滚日志模式。
fn genuine_db_at(version: i64, wal: bool) -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("data.db");
    let conn = Connection::open(&path).expect("create db");
    if wal {
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        })
        .expect("wal");
    }
    Database::run_migrations_to(&conn, version).expect("migrate to version");
    (dir, path)
}

/// 一个文件的摘要：长度 + FNV-1a 64。断言失败时只打印摘要，不打印整个库。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Digest(usize, u64);

fn digest(bytes: &[u8]) -> Digest {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    Digest(bytes.len(), hash)
}

/// 主库、`-wal`、`-shm` 三个文件的摘要（不存在为 `None`）。
fn snapshot(path: &Path) -> [Option<Digest>; 3] {
    let side = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        std::fs::read(PathBuf::from(name)).ok().map(|b| digest(&b))
    };
    [
        std::fs::read(path).ok().map(|b| digest(&b)),
        side("-wal"),
        side("-shm"),
    ]
}

fn open(
    path: &Path,
    window: RangeInclusive<i64>,
    when_older: WhenOlder,
) -> Result<FollowerDatabase, FollowerOpenError> {
    Database::open_follower_with(
        path,
        FollowerOptions {
            window,
            when_older,
            platform: HostPlatform::default(),
        },
    )
}

fn insert_todo(db: &Database, id: &str) -> Result<usize, String> {
    db.connection()
        .expect("conn")
        .execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES (?1, 't', 'now', 'now')",
            [id],
        )
        .map_err(|e| e.to_string())
}

fn count_todos(db: &Database) -> i64 {
    db.connection()
        .expect("conn")
        .query_row("SELECT COUNT(*) FROM todos", [], |row| row.get(0))
        .expect("count")
}

fn journal_mode_of(path: &Path) -> String {
    Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("inspect")
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal_mode")
}

#[test]
fn genuine_fixture_really_has_the_old_schema() {
    let (_dir, path) = genuine_db_at(50, true);
    let conn = Connection::open(&path).expect("inspect");
    let columns: Vec<String> = conn
        .prepare("PRAGMA table_info(workflow_tasks)")
        .expect("prepare")
        .query_map([], |row| row.get::<_, String>(1))
        .expect("query")
        .map(|c| c.expect("col"))
        .collect();
    assert!(!columns.is_empty());
    assert!(!columns.contains(&"claim_generation".to_string()));
    let max: i64 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("max");
    assert_eq!(max, 50);
}

#[test]
fn genuine_v50_db_is_rejected_by_the_daemon_window_without_migrating() {
    let (_dir, path) = genuine_db_at(50, true);
    let before = snapshot(&path);
    let error = open(&path, daemon_follower_window(), WhenOlder::Reject)
        .err()
        .expect("must reject");
    assert_eq!(
        error,
        FollowerOpenError::SchemaTooOld {
            found: 50,
            window: daemon_follower_window(),
        }
    );
    assert_unchanged_for_a_wal_reader(&before, &snapshot(&path));
}

/// WAL 读者的保证：主库逐字节不变；`-wal` 原来有就逐字节不变，原来没有最多出现一个空文件；
/// `-shm` 是 wal-index（共享内存，不是库内容），读者要用它取读锁，允许出现或变化。
fn assert_unchanged_for_a_wal_reader(before: &[Option<Digest>; 3], after: &[Option<Digest>; 3]) {
    assert_eq!(after[0], before[0], "main database file changed");
    match &before[1] {
        Some(wal) => assert_eq!(after[1].as_ref(), Some(wal), "-wal changed or was removed"),
        None => assert!(
            after[1].as_ref().is_none_or(|wal| wal.0 == 0),
            "reader wrote WAL frames: {:?}",
            after[1]
        ),
    }
}

// ---- 不改 journal_mode、只读连接不写 ----

#[test]
fn rollback_journal_db_in_window_is_refused_and_left_untouched() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, false);
    let before = snapshot(&path);
    let error = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject)
        .err()
        .expect("non-WAL in window must be refused");
    assert_eq!(
        error,
        FollowerOpenError::NotWal {
            path: path.clone(),
            journal_mode: "delete".to_string(),
        }
    );
    assert_eq!(error.code(), "DB_FOLLOWER_NOT_WAL");
    assert_eq!(snapshot(&path), before);
    assert_eq!(journal_mode_of(&path), "delete");
}

#[test]
fn rollback_journal_db_out_of_window_opens_read_only_untouched() {
    let (_dir, path) = genuine_db_at(50, false);
    let before = snapshot(&path);
    let follower = open(&path, daemon_follower_window(), WhenOlder::ReadOnly).expect("open");
    assert_eq!(
        follower.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
    );
    assert_eq!(count_todos(&follower.database), 0);
    insert_todo(&follower.database, "x").expect_err("read-only");
    drop(follower);
    assert_eq!(snapshot(&path), before);
    assert_eq!(journal_mode_of(&path), "delete");
}

/// 崩溃现场：WAL 里有没 checkpoint 的帧、没有别的连接。只读 follower 关闭时
/// 不得 checkpoint（主库变）也不得删 `-wal`。
#[test]
fn read_only_follower_never_checkpoints_pending_wal_frames() {
    let (dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let copy_dir = TempDir::new().expect("copy dir");
    let copy = copy_dir.path().join("data.db");
    {
        let writer = Connection::open(&path).expect("writer");
        writer
            .query_row("PRAGMA wal_autocheckpoint = 0", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("no autocheckpoint");
        writer
            .execute(
                "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('w', 't', 'now', 'now')",
                [],
            )
            .expect("write");
        for suffix in ["", "-wal", "-shm"] {
            std::fs::copy(
                format!("{}{suffix}", path.display()),
                format!("{}{suffix}", copy.display()),
            )
            .expect("copy crash image");
        }
    }
    drop(dir);
    let before = snapshot(&copy);
    assert!(before[1].as_ref().is_some_and(|wal| wal.0 > 0));

    for window in [
        1..=LATEST_SCHEMA_VERSION - 1,
        LATEST_SCHEMA_VERSION + 1..=LATEST_SCHEMA_VERSION + 2,
    ] {
        let follower = open(&copy, window, WhenOlder::ReadOnly).expect("open");
        assert!(follower.is_read_only());
        assert_eq!(
            count_todos(&follower.database),
            1,
            "pending frame is visible"
        );
        drop(follower);
        assert_unchanged_for_a_wal_reader(&before, &snapshot(&copy));
    }
}

/// 桌面开着库（WAL 有未 checkpoint 的帧）时，读写 follower 打开、读、关闭都不写库。
#[test]
fn read_write_follower_open_and_close_writes_nothing() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let desktop = Connection::open(&path).expect("desktop");
    desktop
        .query_row("PRAGMA wal_autocheckpoint = 0", [], |row| {
            row.get::<_, i64>(0)
        })
        .expect("no autocheckpoint");
    desktop
        .execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('d', 't', 'now', 'now')",
            [],
        )
        .expect("desktop write");
    let before = snapshot(&path);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    assert_eq!(count_todos(&follower.database), 1);
    drop(follower);
    assert_unchanged_for_a_wal_reader(&before, &snapshot(&path));
    assert_eq!(journal_mode_of(&path), "wal");
}

// ---- 窗口在打开之后变化 ----

/// 竞态：follower 打开时在窗口内，之后桌面迁出窗口。不调 refresh，写入也必须在事务内被拦。
#[test]
fn desktop_migrating_past_the_window_blocks_follower_writes_in_the_transaction() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(
        insert_todo(&follower.database, "before").expect("in window"),
        1
    );

    let desktop = Connection::open(&path).expect("desktop");
    desktop
        .execute(
            "INSERT INTO schema_migrations (version, description) VALUES (?1, 'newer desktop')",
            [LATEST_SCHEMA_VERSION + 1],
        )
        .expect("desktop migrates");

    let error = insert_todo(&follower.database, "after").expect_err("must be blocked");
    assert!(error.contains(SCHEMA_OUT_OF_WINDOW_MARKER), "{error}");
    let error = follower
        .database
        .connection()
        .expect("conn")
        .execute("UPDATE todos SET title = 'x'", [])
        .expect_err("update blocked")
        .to_string();
    assert!(error.contains(SCHEMA_OUT_OF_WINDOW_MARKER), "{error}");
    let error = follower
        .database
        .connection()
        .expect("conn")
        .execute("DELETE FROM todos", [])
        .expect_err("delete blocked")
        .to_string();
    assert!(error.contains(SCHEMA_OUT_OF_WINDOW_MARKER), "{error}");
    assert_eq!(count_todos(&follower.database), 1);

    let status = follower
        .database
        .refresh_follower()
        .expect("refresh")
        .expect("follower");
    assert_eq!(status.schema_version, LATEST_SCHEMA_VERSION + 1);
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    assert_eq!(follower.database.follower_status(), Some(status));
    let error = insert_todo(&follower.database, "later").expect_err("read-only now");
    assert!(error.contains("readonly"), "{error}");
}

/// 反方向：follower 因库旧而只读，桌面把库真的迁进窗口后，refresh 升为读写。
#[test]
fn desktop_migrating_an_old_db_into_the_window_upgrades_the_follower() {
    let (_dir, path) = genuine_db_at(50, true);
    let follower = open(&path, daemon_follower_window(), WhenOlder::ReadOnly).expect("open");
    assert!(follower.is_read_only());
    insert_todo(&follower.database, "early").expect_err("read-only while old");

    let refreshed = follower.database.refresh_follower().expect("refresh");
    assert_eq!(
        refreshed.map(|s| s.access),
        Some(FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder))
    );

    let desktop = Database::new(path.clone()).expect("desktop migrates for real");
    let status = follower
        .database
        .refresh_follower()
        .expect("refresh")
        .expect("follower");
    assert_eq!(status.schema_version, LATEST_SCHEMA_VERSION);
    assert_eq!(status.access, FollowerAccess::ReadWrite);
    assert_eq!(
        insert_todo(&follower.database, "late").expect("writable"),
        1
    );
    drop(desktop);
}

#[test]
fn refresh_keeps_a_non_wal_db_read_only() {
    let (_dir, path) = genuine_db_at(50, false);
    let follower = open(&path, daemon_follower_window(), WhenOlder::ReadOnly).expect("open");
    {
        let conn = Connection::open(&path).expect("migrate without WAL");
        Database::run_migrations_to(&conn, LATEST_SCHEMA_VERSION).expect("migrate");
    }
    let status = follower
        .database
        .refresh_follower()
        .expect("refresh")
        .expect("follower");
    assert_eq!(status.schema_version, LATEST_SCHEMA_VERSION);
    assert!(status.is_read_only());
    insert_todo(&follower.database, "x").expect_err("still read-only");
    assert_eq!(journal_mode_of(&path), "delete");
}

#[test]
fn window_guard_covers_every_table_for_every_write_kind() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    let conn = follower.database.connection().expect("conn");
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM main.sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .expect("tables");
    let triggers: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_temp_master WHERE type = 'trigger'",
            [],
            |row| row.get(0),
        )
        .expect("triggers");
    assert!(tables > 10);
    assert_eq!(triggers, tables * 3);
}

#[test]
fn non_follower_databases_have_no_follower_status() {
    let db = Database::new_in_memory().expect("db");
    assert_eq!(db.follower_status(), None);
    assert_eq!(db.refresh_follower().expect("refresh"), None);
}
