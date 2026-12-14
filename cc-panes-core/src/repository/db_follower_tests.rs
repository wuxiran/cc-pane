use super::*;
use tempfile::TempDir;

/// 建一个迁到最新的文件库，再改 `schema_migrations` 让它「看起来」停在 `version`。
/// `version > LATEST` 时补一行假迁移，模拟更新的桌面迁过。
fn seeded_db(version: i64) -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("data.db");
    {
        let db = Database::new(path.clone()).expect("migrate fresh db");
        let conn = db.connection().expect("conn");
        conn.execute(
            "DELETE FROM schema_migrations WHERE version > ?1",
            [version],
        )
        .expect("trim versions");
        if version > LATEST_SCHEMA_VERSION {
            conn.execute(
                "INSERT INTO schema_migrations (version, description) VALUES (?1, 'from the future')",
                [version],
            )
            .expect("future version");
        }
    }
    (dir, path)
}

fn migration_rows(path: &Path) -> (i64, i64) {
    let conn = Connection::open(path).expect("inspect db");
    conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .expect("count migrations")
}

fn native() -> HostPlatform {
    HostPlatform::default()
}

fn wsl() -> HostPlatform {
    HostPlatform {
        under_wsl: true,
        drvfs_mounts: Vec::new(),
    }
}

fn options(window: RangeInclusive<i64>, when_older: WhenOlder) -> FollowerOptions {
    FollowerOptions {
        window,
        when_older,
        platform: native(),
    }
}

fn open(
    path: &Path,
    window: RangeInclusive<i64>,
    when_older: WhenOlder,
) -> Result<FollowerDatabase, FollowerOpenError> {
    Database::open_follower_with(path, options(window, when_older))
}

const PROBE_INSERT: &str =
    "INSERT INTO todos (id, title, status, priority, created_at, updated_at) \
     VALUES ('follower-probe', 'probe', 'todo', 'medium', 'now', 'now')";

/// 经唯一写入口 `follower_write_tx` 写。
fn try_write(follower: &FollowerDatabase) -> Result<usize, FollowerWriteError> {
    follower.database.follower_write_tx(|tx| {
        tx.execute(PROBE_INSERT, [])
            .map_err(|e| AppError::from(e.to_string()))
    })
}

/// 绕过写入口直接用连接写。
fn try_raw_write(follower: &FollowerDatabase) -> Result<usize, rusqlite::Error> {
    follower
        .database
        .conn
        .lock()
        .expect("conn")
        .execute(PROBE_INSERT, [])
}

// ---- 窗口常量 ----

#[test]
fn latest_schema_version_tracks_the_last_migration() {
    assert_eq!(
        LATEST_SCHEMA_VERSION,
        MIGRATIONS.last().expect("migrations").version
    );
}

#[test]
fn daemon_window_is_v51_to_latest() {
    assert_eq!(DAEMON_FOLLOWER_MIN_SCHEMA_VERSION, 51);
    assert_eq!(daemon_follower_window(), 51..=LATEST_SCHEMA_VERSION);
}

#[test]
fn classify_is_inclusive_on_both_bounds() {
    let window = 40..=45;
    assert_eq!(SchemaPosition::classify(39, &window), SchemaPosition::Older);
    assert_eq!(
        SchemaPosition::classify(40, &window),
        SchemaPosition::InWindow
    );
    assert_eq!(
        SchemaPosition::classify(45, &window),
        SchemaPosition::InWindow
    );
    assert_eq!(SchemaPosition::classify(46, &window), SchemaPosition::Newer);
}

// ---- 窗口边界（真实文件库） ----

#[test]
fn db_exactly_at_min_opens_read_write() {
    let (_dir, path) = seeded_db(45);
    let follower = open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(follower.schema_version, 45);
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    assert_eq!(follower.position(), SchemaPosition::InWindow);
    assert_eq!(try_write(&follower).expect("write allowed"), 1);
}

#[test]
fn db_one_below_min_is_rejected_with_a_typed_error() {
    let (_dir, path) = seeded_db(44);
    let error = open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::Reject)
        .err()
        .expect("must reject");
    assert_eq!(
        error,
        FollowerOpenError::SchemaTooOld {
            found: 44,
            window: 45..=LATEST_SCHEMA_VERSION,
        }
    );
    assert_eq!(error.code(), "DB_SCHEMA_TOO_OLD");
}

#[test]
fn db_below_min_opens_read_only_when_asked() {
    let (_dir, path) = seeded_db(44);
    let follower = open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::ReadOnly).expect("open");
    assert_eq!(
        follower.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
    );
    assert!(follower.is_read_only());
    let error = try_write(&follower).expect_err("write must fail");
    assert!(
        matches!(error, FollowerWriteError::NotWritable { .. }),
        "unexpected error: {error:?}"
    );
    let error = try_raw_write(&follower).expect_err("raw write must fail");
    assert!(
        error.to_string().contains("readonly"),
        "unexpected error: {error}"
    );
}

#[test]
fn db_exactly_at_max_opens_read_write() {
    let (_dir, path) = seeded_db(LATEST_SCHEMA_VERSION);
    let follower = open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(follower.access, FollowerAccess::ReadWrite);
    assert_eq!(try_write(&follower).expect("write allowed"), 1);
}

#[test]
fn db_one_above_max_opens_read_only_and_reads_still_work() {
    let (_dir, path) = seeded_db(LATEST_SCHEMA_VERSION + 1);
    let follower = open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    assert_eq!(follower.schema_version, LATEST_SCHEMA_VERSION + 1);
    assert_eq!(
        follower.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer)
    );
    assert_eq!(follower.position(), SchemaPosition::Newer);
    try_write(&follower).expect_err("write must fail");
    let todos: i64 = follower
        .database
        .conn
        .lock()
        .expect("conn")
        .query_row("SELECT COUNT(*) FROM todos", [], |row| row.get(0))
        .expect("read");
    assert_eq!(todos, 0);
}

#[test]
fn read_write_follower_uses_the_same_connection_settings_as_new() {
    let (_dir, path) = seeded_db(LATEST_SCHEMA_VERSION);
    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("open");
    let conn = follower.database.conn.lock().expect("conn");
    let journal: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("journal_mode");
    let foreign_keys: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .expect("foreign_keys");
    let query_only: i64 = conn
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .expect("query_only");
    assert_eq!(journal, "wal");
    assert_eq!(foreign_keys, 1);
    assert_eq!(query_only, 1, "writes only through follower_write_tx");
}

#[test]
fn empty_window_is_rejected() {
    let (_dir, path) = seeded_db(LATEST_SCHEMA_VERSION);
    #[allow(clippy::reversed_empty_ranges)]
    let window = 10..=9;
    let error = open(&path, window.clone(), WhenOlder::Reject)
        .err()
        .expect("must reject");
    assert_eq!(error, FollowerOpenError::InvalidWindow { window });
}

// ---- 不跑迁移、不写 schema_migrations ----

#[test]
fn follower_open_leaves_schema_migrations_untouched() {
    for (version, when_older) in [
        (LATEST_SCHEMA_VERSION, WhenOlder::Reject),
        (40, WhenOlder::ReadOnly),
        (LATEST_SCHEMA_VERSION + 1, WhenOlder::Reject),
    ] {
        let (_dir, path) = seeded_db(version);
        let before = migration_rows(&path);
        let follower = open(&path, 45..=LATEST_SCHEMA_VERSION, when_older).expect("follower open");
        drop(follower);
        assert_eq!(
            migration_rows(&path),
            before,
            "schema_migrations changed after follower open at v{version}"
        );
    }
}

/// 只读 follower 不改 `journal_mode`，库文件逐字节不变。
#[test]
fn read_only_follower_leaves_the_file_byte_identical() {
    for version in [40, LATEST_SCHEMA_VERSION + 1] {
        let (_dir, path) = seeded_db(version);
        let before = std::fs::read(&path).expect("read db");
        let follower = open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::ReadOnly).expect("open");
        assert!(follower.is_read_only());
        drop(follower);
        assert_eq!(
            std::fs::read(&path).expect("read db"),
            before,
            "read-only follower changed the database file at v{version}"
        );
        let journal: String = Connection::open(&path)
            .expect("inspect")
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal_mode");
        assert_eq!(journal, "wal");
    }
}

#[test]
fn rejected_old_db_is_not_migrated() {
    let (_dir, path) = seeded_db(40);
    let before = migration_rows(&path);
    open(&path, 45..=LATEST_SCHEMA_VERSION, WhenOlder::Reject)
        .err()
        .expect("must reject");
    assert_eq!(migration_rows(&path), before);
}

#[test]
fn follower_never_creates_schema_migrations() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("data.db");
    Connection::open(&path)
        .expect("create bare db")
        .execute_batch("CREATE TABLE unrelated (id INTEGER PRIMARY KEY);")
        .expect("seed");

    let error = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject)
        .err()
        .expect("v0 is below any window");
    assert!(matches!(
        error,
        FollowerOpenError::SchemaTooOld { found: 0, .. }
    ));

    let follower = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::ReadOnly).expect("open");
    assert_eq!(follower.schema_version, 0);
    assert_eq!(follower.database.read_schema_version().expect("version"), 0);
    drop(follower);

    let exists: bool = Connection::open(&path)
        .expect("inspect")
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'schema_migrations')",
            [],
            |row| row.get(0),
        )
        .expect("query");
    assert!(!exists, "follower created schema_migrations");
}

#[test]
fn follower_never_creates_the_database_file() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("data.db");
    let error = open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::ReadOnly)
        .err()
        .expect("missing db");
    assert_eq!(error, FollowerOpenError::Missing { path: path.clone() });
    assert!(!path.exists());
}

// ---- drvfs ----

#[test]
fn mnt_drive_paths_are_drvfs_only_under_wsl() {
    let path = Path::new("/mnt/c/Users/x/.cc-panes/data.db");
    assert!(wsl().is_on_drvfs(path));
    assert!(wsl().is_on_drvfs(Path::new("/mnt/d")));
    assert!(!native().is_on_drvfs(path));
}

#[test]
fn non_drive_mnt_paths_are_not_drvfs() {
    for path in [
        "/mnt/wsl/data.db",
        "/mnt/cc/data.db",
        "/home/x/.cc-panes/data.db",
        "mnt/c/data.db",
        "/var/mnt/c/data.db",
    ] {
        assert!(!wsl().is_on_drvfs(Path::new(path)), "{path}");
    }
}

#[test]
fn custom_drvfs_mount_points_are_rejected() {
    let platform = HostPlatform {
        under_wsl: true,
        drvfs_mounts: vec![PathBuf::from("/win/c")],
    };
    assert!(platform.is_on_drvfs(Path::new("/win/c/Users/x/data.db")));
    assert!(!platform.is_on_drvfs(Path::new("/win/cx/data.db")));
}

#[cfg(unix)]
#[test]
fn symlink_into_a_drvfs_mount_is_rejected() {
    let mount = TempDir::new().expect("mount");
    let elsewhere = TempDir::new().expect("elsewhere");
    let link = elsewhere.path().join("link");
    std::os::unix::fs::symlink(mount.path(), &link).expect("symlink");
    let platform = HostPlatform {
        under_wsl: true,
        drvfs_mounts: vec![std::fs::canonicalize(mount.path()).expect("canon")],
    };
    assert!(platform.is_on_drvfs(&link.join("data.db")));
}

#[test]
fn open_follower_refuses_drvfs_before_touching_the_file() {
    let error = Database::open_follower_with(
        Path::new("/mnt/c/Users/x/.cc-panes/data.db"),
        FollowerOptions {
            window: 1..=LATEST_SCHEMA_VERSION,
            when_older: WhenOlder::ReadOnly,
            platform: wsl(),
        },
    )
    .err()
    .expect("must refuse drvfs");
    assert_eq!(
        error,
        FollowerOpenError::OnDrvfs {
            path: PathBuf::from("/mnt/c/Users/x/.cc-panes/data.db"),
        }
    );
    assert_eq!(AppError::from(error).code(), Some("DB_FOLLOWER_ON_DRVFS"));
}

#[test]
fn real_db_under_a_drvfs_mount_is_refused_but_opens_natively() {
    let (dir, path) = seeded_db(LATEST_SCHEMA_VERSION);
    let platform = HostPlatform {
        under_wsl: true,
        drvfs_mounts: vec![std::fs::canonicalize(dir.path()).expect("canon")],
    };
    let refused = Database::open_follower_with(
        &path,
        FollowerOptions {
            window: 1..=LATEST_SCHEMA_VERSION,
            when_older: WhenOlder::Reject,
            platform,
        },
    );
    assert!(matches!(refused, Err(FollowerOpenError::OnDrvfs { .. })));
    open(&path, 1..=LATEST_SCHEMA_VERSION, WhenOlder::Reject).expect("native open works");
}

#[test]
fn parses_wsl1_and_wsl2_drvfs_mounts() {
    let mounts = "\
rootfs / wslfs rw,noatime 0 0
C:\\134 /mnt/c 9p rw,noatime,dirsync,aname=drvfs;path=C:\\;uid=1000;gid=1000;symlinkroot=/mnt/ 0 0
D: /mnt/d drvfs rw,noatime,uid=1000 0 0
E:\\134 /mnt/my\\040drive 9p rw,aname=drvfs;path=E:\\ 0 0
none /mnt/wsl tmpfs rw,relatime 0 0
wsl /mnt/wslg 9p rw,aname=wslg 0 0
";
    assert_eq!(
        parse_drvfs_mounts(mounts),
        vec![
            PathBuf::from("/mnt/c"),
            PathBuf::from("/mnt/d"),
            PathBuf::from("/mnt/my drive"),
        ]
    );
}

#[test]
fn wsl_kernel_release_detection() {
    assert!(is_wsl_kernel_release("5.15.167.4-microsoft-standard-WSL2"));
    assert!(is_wsl_kernel_release("4.4.0-19041-Microsoft"));
    assert!(!is_wsl_kernel_release("6.8.0-45-generic"));
}

#[test]
fn error_codes_map_into_app_error() {
    let error: AppError = FollowerOpenError::SchemaTooOld {
        found: 40,
        window: 45..=52,
    }
    .into();
    assert_eq!(error.code(), Some("DB_SCHEMA_TOO_OLD"));
    let params = error.params().expect("params");
    assert_eq!(params.get("found").map(String::as_str), Some("40"));
    assert_eq!(params.get("min").map(String::as_str), Some("45"));
    assert_eq!(params.get("max").map(String::as_str), Some("52"));
}
