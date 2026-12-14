//! follower 的写入保证与并发升级（Codex 第一轮 3、4、8 条；第二轮 3、5、6、8 条）。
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
    db.conn
        .lock()
        .expect("conn")
        .execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES (?1, 't', 'now', 'now')",
            [id],
        )
        .map_err(|e| e.to_string())
}

fn count_todos(db: &Database) -> i64 {
    db.conn
        .lock()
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

/// daemon 窗口的下限是 S4 的在途启动 fencing 列（V54）：真实 V52 库（没有 `orchestration_leases`）
/// 和真实 V53 库（有租约表、没有 `workflow_tasks.launch_epoch`）都被拒且不被迁移；
/// 真实 V54 库读写打开，租约表和 launch 列都在（Codex S8b-R 第一轮第 3 条）。
#[test]
fn daemon_window_starts_at_the_launch_fencing_migration() {
    for old in [52, 53] {
        let (_dir, path) = genuine_db_at(old, true);
        let before = snapshot(&path);
        let error = open(&path, daemon_follower_window(), WhenOlder::Reject)
            .err()
            .expect("older than the daemon window");
        assert_eq!(
            error,
            FollowerOpenError::SchemaTooOld {
                found: old,
                window: daemon_follower_window(),
            }
        );
        assert_unchanged_for_a_wal_reader(&before, &snapshot(&path));
    }

    let (_dir54, path54) = genuine_db_at(54, true);
    let follower = open(&path54, daemon_follower_window(), WhenOlder::Reject).expect("V54 opens");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    let (leases, launch_columns): (i64, i64) = follower
        .database
        .follower_read(|r| {
            r.query_row(
                "SELECT
                    (SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'orchestration_leases'),
                    (SELECT COUNT(*) FROM pragma_table_info('workflow_tasks')
                      WHERE name IN ('launch_epoch', 'launch_started_at'))",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
        })
        .expect("read");
    assert_eq!((leases, launch_columns), (1, 2));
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

/// 崩溃现场 + 窗口内 + 没有别的连接：读写 follower 是最后一条连接，关闭时也不得
/// checkpoint（主库变）或删 `-wal`（Codex 第二轮第 5 条，`SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`）。
#[test]
fn read_write_follower_closing_last_never_checkpoints_a_crash_image() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let copy_dir = TempDir::new().expect("copy dir");
    let copy = crash_image_with_pending_frames(&path, copy_dir.path());
    let before = snapshot(&copy);
    assert!(before[1].as_ref().is_some_and(|wal| wal.0 > 0));

    let follower = open(&copy, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    assert_eq!(
        count_todos(&follower.database),
        1,
        "pending frame is visible"
    );
    drop(follower);

    let after = snapshot(&copy);
    assert_eq!(
        after[0], before[0],
        "main database file changed (checkpoint on close)"
    );
    assert_eq!(after[1], before[1], "-wal changed or was removed");
}

/// 随附连接（`Database::open_companion`）同样不得在关闭时 checkpoint 崩溃现场，
/// 无论关闭时是 `query_only` 还是已经放开写（Codex S2b 复审 SHOULD-FIX 5）。
#[test]
fn companion_connection_closing_last_never_checkpoints_a_crash_image() {
    for writable in [false, true] {
        let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
        let copy_dir = TempDir::new().expect("copy dir");
        let copy = crash_image_with_pending_frames(&path, copy_dir.path());
        let before = snapshot(&copy);
        assert!(before[1].as_ref().is_some_and(|wal| wal.0 > 0));

        let companion = Database::open_companion(&copy).expect("open companion");
        if writable {
            companion.set_query_only(false).expect("writable");
        }
        assert_eq!(count_todos(&companion), 1, "pending frame is visible");
        drop(companion);

        let after = snapshot(&copy);
        assert_eq!(
            after[0], before[0],
            "main file changed on close (writable={writable})"
        );
        assert_eq!(
            after[1], before[1],
            "-wal changed or removed (writable={writable})"
        );
    }
}

/// 复制一个「WAL 里有未 checkpoint 的帧、没有任何连接」的崩溃现场到 `dir/data.db`。
fn crash_image_with_pending_frames(path: &Path, dir: &Path) -> PathBuf {
    let copy = dir.join("data.db");
    let writer = Connection::open(path).expect("writer");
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
    copy
}

// ---- 写入边界：follower_write_tx ----

fn insert_todo_tx(db: &Database, id: &str) -> Result<usize, FollowerWriteError> {
    db.follower_write_tx(|tx| {
        tx.execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES (?1, 't', 'now', 'now')",
            [id],
        )
        .map_err(|e| AppError::from(e.to_string()))
    })
}

fn insert_workbench_task_tx(db: &Database, id: &str) -> Result<usize, FollowerWriteError> {
    db.follower_write_tx(|tx| {
        tx.execute(
            "INSERT INTO workbench_tasks (id, title, project_path, created_at, updated_at, last_touched_at)
             VALUES (?1, 't', '/p', 'now', 'now', 'now')",
            [id],
        )
        .map_err(|e| AppError::from(e.to_string()))
    })
}

fn count_workbench_tasks(db: &Database) -> i64 {
    db.conn
        .lock()
        .expect("conn")
        .query_row("SELECT COUNT(*) FROM workbench_tasks", [], |row| row.get(0))
        .expect("count")
}

/// 窗口内但不是最新的真实旧库（V51，窗口 51..=52）：读写 follower 打开后既不补跑 V52，
/// 也不写 `schema_migrations`。截短 `schema_migrations` 的夹具测不出这一点——在那种库上
/// 重跑迁移会因重复加列失败并回滚。
#[test]
fn read_write_follower_never_migrates_a_genuinely_older_in_window_db() {
    let (_dir, path) = genuine_db_at(51, true);
    let follower = open(&path, 51..=52, WhenOlder::Reject).expect("open at V51");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    assert_eq!(
        follower.database.read_schema_version().expect("version"),
        51
    );
    let workbench_tables: i64 = follower
        .database
        .conn
        .lock()
        .expect("conn")
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'workbench_%'",
            [],
            |row| row.get(0),
        )
        .expect("tables");
    assert_eq!(workbench_tables, 0, "V52 must not have been applied");
}

/// Codex 第二轮第 3 条的复现：打开时 V51、窗口 51..=52；另一条连接跑真实的 V52（建 workbench
/// 表，打开之后才出现的表），再升到 V53。之后经 `follower_write_tx` 写 V52 的表必须被拒。
#[test]
fn write_tx_rejects_writes_to_tables_created_after_open_once_the_schema_leaves_the_window() {
    let (_dir, path) = genuine_db_at(51, true);
    let follower = open(&path, 51..=52, WhenOlder::Reject).expect("open at V51");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);

    let desktop = Connection::open(&path).expect("desktop");
    Database::run_migrations_to(&desktop, 52).expect("real V52");
    assert_eq!(
        insert_workbench_task_tx(&follower.database, "in-window").expect("V52 is in window"),
        1
    );

    desktop
        .execute(
            "INSERT INTO schema_migrations (version, description) VALUES (53, 'newer desktop')",
            [],
        )
        .expect("desktop moves to V53");
    let error =
        insert_workbench_task_tx(&follower.database, "after").expect_err("must be rejected");
    match &error {
        FollowerWriteError::OutOfWindow { found, window } => {
            assert_eq!(*found, 53);
            assert_eq!(*window, 51..=52);
        }
        other => panic!("expected OutOfWindow, got {other:?}"),
    }
    assert_eq!(
        AppError::from(error).code(),
        Some("DB_SCHEMA_OUT_OF_WINDOW")
    );
    assert_eq!(count_workbench_tasks(&follower.database), 1);
    assert_eq!(
        follower.database.follower_status().map(|s| s.access),
        Some(FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer))
    );
    assert!(matches!(
        insert_todo_tx(&follower.database, "again"),
        Err(FollowerWriteError::NotWritable { .. })
    ));

    let status = follower
        .database
        .refresh_follower()
        .expect("refresh")
        .expect("follower");
    assert_eq!(status.schema_version, 53);
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    let error = insert_todo(&follower.database, "raw").expect_err("read-only handle now");
    assert!(error.contains("readonly"), "{error}");
    assert!(
        handle_is_read_only(&follower.database),
        "refresh swaps in a read-only handle"
    );
}

/// 句柄本身是否只读（`query_only` 也报 readonly，所以单看写入错误分不出来）。
fn handle_is_read_only(db: &Database) -> bool {
    db.conn
        .lock()
        .expect("conn")
        .is_readonly(rusqlite::DatabaseName::Main)
        .expect("is_readonly")
}

/// `BEGIN IMMEDIATE`：follower 写事务进行中，桌面的迁移拿不到写锁，插不进来。
/// （DEFERRED 时桌面能在版本检查之后提交新版本，窗口检查就过期了。）
#[test]
fn desktop_cannot_migrate_while_a_follower_write_is_in_flight() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    let desktop = Connection::open(&path).expect("desktop");
    desktop
        .busy_timeout(std::time::Duration::ZERO)
        .expect("no busy wait");
    let bump = format!(
        "INSERT INTO schema_migrations (version, description) VALUES ({}, 'newer desktop')",
        LATEST_SCHEMA_VERSION + 1
    );
    let attempted = follower
        .database
        .follower_write_tx(|tx| {
            let attempt = desktop.execute(&bump, []);
            tx.execute(
                "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('f', 't', 'now', 'now')",
                [],
            )
            .map_err(|e| AppError::from(e.to_string()))?;
            Ok(attempt.map_err(|e| e.to_string()))
        })
        .expect("follower write commits");
    let error = attempted.expect_err("desktop migration must wait for the follower write");
    assert!(
        error.contains("locked") || error.contains("busy"),
        "{error}"
    );
    assert_eq!(count_todos(&follower.database), 1);
    assert_eq!(
        follower.database.read_schema_version().expect("version"),
        LATEST_SCHEMA_VERSION
    );
}

/// 绕过 `follower_write_tx` 直接拿连接写：读写 follower 平时 `query_only`，写不进去。
#[test]
fn read_write_follower_refuses_writes_outside_write_tx() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    for sql in [
        "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('x', 't', 'now', 'now')",
        "UPDATE todos SET title = 'x'",
        "DELETE FROM todos",
    ] {
        let error = follower
            .database
            .conn
            .lock()
            .expect("conn")
            .execute(sql, [])
            .expect_err(sql)
            .to_string();
        assert!(error.contains("readonly"), "{sql}: {error}");
    }
    assert_eq!(
        insert_todo_tx(&follower.database, "ok").expect("write tx"),
        1
    );
    insert_todo(&follower.database, "raw-after").expect_err("query_only restored after commit");
}

/// 写入闭包失败：整个事务回滚，`query_only` 照样恢复。
#[test]
fn write_tx_rolls_back_when_the_writer_fails() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    let error = follower
        .database
        .follower_write_tx(|tx| -> Result<(), AppError> {
            tx.execute(
                "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('a', 't', 'now', 'now')",
                [],
            )
            .map_err(|e| AppError::from(e.to_string()))?;
            Err(AppError::from("writer gave up".to_string()))
        })
        .expect_err("writer error");
    assert!(matches!(error, FollowerWriteError::Writer(_)), "{error:?}");
    assert_eq!(count_todos(&follower.database), 0);
    insert_todo(&follower.database, "raw").expect_err("query_only restored after rollback");
    assert_eq!(
        follower.database.follower_status().map(|s| s.access),
        Some(FollowerAccess::ReadWrite)
    );
}

#[test]
fn write_tx_refuses_read_only_followers_and_plain_databases() {
    let (_dir, path) = genuine_db_at(50, true);
    let follower = open(&path, daemon_follower_window(), WhenOlder::ReadOnly).expect("open");
    let error = insert_todo_tx(&follower.database, "x").expect_err("read-only");
    assert!(matches!(
        error,
        FollowerWriteError::NotWritable {
            access: FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
        }
    ));
    assert_eq!(AppError::from(error).code(), Some("DB_FOLLOWER_READ_ONLY"));

    let plain = Database::new_in_memory().expect("db");
    assert!(matches!(
        insert_todo_tx(&plain, "x"),
        Err(FollowerWriteError::NotFollower)
    ));
}

// ---- 句柄的真实权限（Codex 第二轮第 8 条）----

/// 文件不可写时 SQLite 会静默给只读句柄：版本在窗口内也要报只读。
#[cfg(unix)]
#[test]
fn unwritable_file_in_window_is_reported_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).expect("chmod");
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(
        follower.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::FileNotWritable)
    );
    assert_eq!(
        follower.database.follower_status().map(|s| s.access),
        Some(follower.access)
    );
    assert!(matches!(
        insert_todo_tx(&follower.database, "x"),
        Err(FollowerWriteError::NotWritable { .. })
    ));
    let status = follower
        .database
        .refresh_follower()
        .expect("refresh")
        .expect("follower");
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::FileNotWritable)
    );
}

/// 旧库只读打开、文件不可写；桌面用它早就开着的可写句柄把库迁进窗口：refresh 升级时
/// 重新打开拿到的是静默只读句柄，必须报只读。
///
/// 桌面连接要一直开着：SQLite 在同一进程里会把已关闭连接的 `O_RDWR` fd 留给同一 inode
/// 复用（还有别的连接持锁时），那样新句柄其实可写，测不到静默退回。
#[cfg(unix)]
#[test]
fn refresh_promotion_checks_the_handle_is_really_writable() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, path) = genuine_db_at(50, true);
    let desktop = Connection::open(&path).expect("desktop keeps a writable handle");
    // 先读一次：让 `-wal` / `-shm` 以正常权限建出来（SQLite 建 `-wal` 时照抄主库的权限）。
    let _: i64 = desktop
        .query_row("SELECT COUNT(*) FROM todos", [], |row| row.get(0))
        .expect("desktop read");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).expect("chmod");
    let follower = open(&path, daemon_follower_window(), WhenOlder::ReadOnly).expect("open");
    Database::run_migrations_to(&desktop, LATEST_SCHEMA_VERSION).expect("migrate");
    let status = follower
        .database
        .refresh_follower()
        .expect("refresh")
        .expect("follower");
    assert_eq!(status.schema_version, LATEST_SCHEMA_VERSION);
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::FileNotWritable)
    );
    drop(desktop);
}

// ---- refresh ----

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
    assert!(!handle_is_read_only(&follower.database));
    assert_eq!(
        insert_todo_tx(&follower.database, "late").expect("writable"),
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
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::NotWal)
    );
    insert_todo(&follower.database, "x").expect_err("still read-only");
    assert_eq!(journal_mode_of(&path), "delete");
}

/// Codex 第二轮第 6 条：重查失败不得沿用旧的「读写」状态。
#[test]
fn failed_refresh_reports_verification_failed_not_the_stale_status() {
    let (_dir, path) = genuine_db_at(LATEST_SCHEMA_VERSION, true);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    {
        let desktop = Connection::open(&path).expect("desktop");
        desktop
            .execute_batch(
                "ALTER TABLE schema_migrations RENAME TO schema_migrations_old;
                 CREATE TABLE schema_migrations (broken TEXT);",
            )
            .expect("break the version table");
    }
    follower
        .database
        .refresh_follower()
        .expect_err("re-check must fail");
    let status = follower.database.follower_status().expect("follower");
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed)
    );
    assert!(status.is_read_only());
    assert!(matches!(
        insert_todo_tx(&follower.database, "x"),
        Err(FollowerWriteError::NotWritable { .. })
    ));
}

#[test]
fn non_follower_databases_have_no_follower_status() {
    let db = Database::new_in_memory().expect("db");
    assert_eq!(db.follower_status(), None);
    assert_eq!(db.refresh_follower().expect("refresh"), None);
}
