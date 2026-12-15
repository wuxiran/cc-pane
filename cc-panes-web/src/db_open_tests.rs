//! docs/123 S2b：随附模式打开 data.db（不迁移、只读降级、路径与别名检查）。

use std::path::PathBuf;

use cc_panes_core::models::storage_health::StorageHealth;
use cc_panes_core::repository::{
    Database, FollowerAccess, HostPlatform, ReadOnlyReason, LATEST_SCHEMA_VERSION,
};

use super::fixtures::DesktopDb;
use super::*;

fn max_version(path: &Path) -> i64 {
    Database::open_companion(path)
        .expect("inspect")
        .read_schema_version()
        .expect("version")
}

fn migration_rows(path: &Path) -> i64 {
    Database::open_companion(path)
        .expect("inspect")
        .connection()
        .expect("conn")
        .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("count")
}

#[test]
fn companion_mode_never_migrates_an_older_database_and_opens_read_only() {
    let fx = DesktopDb::older("never-migrates");
    let rows = migration_rows(&fx.path);
    let opened = open_web_database(&fx.path, EffectiveDbMode::Follower, HostPlatform::default())
        .expect("open");
    assert_eq!(opened.mode, EffectiveDbMode::Follower);
    let status = opened.access.status().expect("restricted");
    assert_eq!(
        status.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
    );
    assert_eq!(status.schema_version, LATEST_SCHEMA_VERSION - 1);
    assert!(!opened.access.is_writable());
    assert!(opened.database.query_only().expect("query_only"));
    // 仓储照常能读（connection() 可用）；写在 SQLite 层被拒。
    let write = opened.database.connection().expect("conn").execute(
        "INSERT INTO schema_migrations (version, description) VALUES (?1, 'x')",
        [LATEST_SCHEMA_VERSION],
    );
    assert!(write.is_err());
    drop(opened);
    assert_eq!(max_version(&fx.path), LATEST_SCHEMA_VERSION - 1);
    assert_eq!(migration_rows(&fx.path), rows, "no migration ran");
}

#[test]
fn companion_mode_in_window_is_writable_through_repositories() {
    let fx = DesktopDb::new("in-window");
    let opened = open_web_database(&fx.path, EffectiveDbMode::Follower, HostPlatform::default())
        .expect("open");
    assert_eq!(
        opened.access.status().expect("restricted").access,
        FollowerAccess::ReadWrite
    );
    assert!(!opened.database.query_only().expect("query_only"));
    let todos = cc_panes_core::repository::TodoRepository::new(opened.database.clone());
    let service = cc_panes_core::services::TodoService::new(std::sync::Arc::new(todos));
    service
        .create_todo(
            serde_json::from_value(serde_json::json!({"title": "web write"})).expect("req"),
        )
        .expect("write through the normal repository");
}

#[test]
fn companion_mode_does_not_create_a_missing_database() {
    let fx = DesktopDb::new("missing");
    let missing = fx.root.join("nope").join("data.db");
    let error = open_web_database(&missing, EffectiveDbMode::Follower, HostPlatform::default())
        .err()
        .expect("missing db is an error");
    assert!(error.to_string().contains("does not exist"), "{error}");
    assert!(!missing.exists());
    assert!(!missing.parent().unwrap().exists());
}

#[test]
fn migrate_mode_is_the_old_behaviour() {
    let fx = DesktopDb::older("migrate");
    let opened = open_web_database(&fx.path, EffectiveDbMode::Migrate, HostPlatform::default())
        .expect("open");
    assert!(!opened.access.is_restricted());
    assert!(opened.access.is_writable());
    drop(opened);
    assert_eq!(max_version(&fx.path), LATEST_SCHEMA_VERSION, "migrated");
}

/// WSL 只在 Linux 上存在；`/mnt/c/...` 在 Windows 上不是绝对路径，会先撞上相对路径检查。
#[cfg(unix)]
#[test]
fn companion_mode_refuses_drvfs_under_wsl() {
    let path = PathBuf::from("/mnt/c/Users/me/.cc-panes/data.db");
    let error = open_web_database(
        &path,
        EffectiveDbMode::Follower,
        HostPlatform {
            under_wsl: true,
            drvfs_mounts: Vec::new(),
        },
    )
    .err()
    .expect("drvfs refused");
    assert!(error.to_string().contains("drvfs"), "{error}");
}

#[test]
fn companion_mode_refuses_memory_uri_and_relative_paths() {
    for path in [
        ":memory:",
        "",
        "file::memory:?cache=shared",
        "file:/tmp/data.db",
        "data.db",
    ] {
        let error = open_web_database(
            Path::new(path),
            EffectiveDbMode::Follower,
            HostPlatform::default(),
        )
        .err()
        .unwrap_or_else(|| panic!("{path:?} must be refused"));
        assert!(error.to_string().contains("refusing"), "{path:?}: {error}");
    }
}

#[test]
fn opened_file_check_rejects_memory_and_other_files() {
    let fx = DesktopDb::new("opened-file");
    let real = Database::open_companion(&fx.path).expect("open");
    ensure_opened_file_is(&real, &fx.path).expect("same file");
    // 经符号链接给的路径也算同一个文件。
    #[cfg(unix)]
    {
        let link = fx.root.join("link.db");
        std::os::unix::fs::symlink(&fx.path, &link).expect("symlink");
        ensure_opened_file_is(&real, &link).expect("symlinked path");
    }
    let memory = Database::new_fallback().expect("memory");
    assert!(ensure_opened_file_is(&memory, &fx.path).is_err());
    let other_path = fx.root.join("other.db");
    let other = Database::new(other_path).expect("other");
    assert!(ensure_opened_file_is(&other, &fx.path).is_err());
}

/// Codex S2b 第二轮 CRITICAL：Unix 上比较 data.db 的身份**不得打开文件**——关闭本进程对
/// data.db 的任何 fd 都会丢掉随附连接的 SQLite POSIX 锁。把文件权限改成 000：只 `stat`
/// 的实现照样认出硬链接，要 `open` 的实现（如 `same-file`）会失败并退回路径比较，判成不同。
#[cfg(unix)]
#[test]
fn same_file_on_unix_never_opens_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let fx = DesktopDb::new("same-file-no-open");
    let target = fx.root.join("locked.db");
    std::fs::write(&target, b"x").expect("write");
    let link = fx.root.join("locked-link.db");
    std::fs::hard_link(&target, &link).expect("hard link");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    if std::fs::File::open(&target).is_ok() {
        // root 无视权限位，这个探针无效。
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).ok();
        return;
    }
    let same = same_file(&target, &link);
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).expect("restore");
    assert!(
        same,
        "hard link recognised by metadata alone, without opening"
    );
    assert!(!same_file(&target, &fx.path));
}

#[test]
fn memory_db_aliasing_data_db_falls_back_loudly_in_companion_mode() {
    let fx = DesktopDb::new("memory-alias");
    let health = StorageHealth::new();
    let memory = open_memory_service(&fx.path, &fx.path, EffectiveDbMode::Follower, &health);
    assert!(memory.delete("absent").is_err(), "fallback rejects writes");
    assert!(health.is_degraded(), "alias refused and reported");
    #[cfg(unix)]
    {
        let link = fx.root.join("memory.db");
        std::os::unix::fs::symlink(&fx.path, &link).expect("symlink");
        let health = StorageHealth::new();
        let _memory = open_memory_service(&link, &fx.path, EffectiveDbMode::Follower, &health);
        assert!(health.is_degraded(), "symlinked alias refused");
        let hard = fx.root.join("hard.db");
        std::fs::hard_link(&fx.path, &hard).expect("hard link");
        let health = StorageHealth::new();
        let _memory = open_memory_service(&hard, &fx.path, EffectiveDbMode::Follower, &health);
        assert!(health.is_degraded(), "hard-linked alias refused");
    }
    // 记忆库没在 data.db 里建表。
    let tables: i64 = Database::open_companion(&fx.path)
        .expect("inspect")
        .connection()
        .expect("conn")
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%memor%'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    let baseline = DesktopDb::new("memory-alias-baseline");
    let baseline_tables: i64 = Database::open_companion(&baseline.path)
        .expect("inspect")
        .connection()
        .expect("conn")
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%memor%'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(tables, baseline_tables);

    // 不同文件照常打开。
    let health = StorageHealth::new();
    let _memory = open_memory_service(
        &fx.root.join("real-memory.db"),
        &fx.path,
        EffectiveDbMode::Follower,
        &health,
    );
    assert!(!health.is_degraded());
}

fn memory_table_count(path: &Path) -> i64 {
    Database::open_companion(path)
        .expect("inspect")
        .connection()
        .expect("conn")
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'memories%'",
            [],
            |row| row.get(0),
        )
        .expect("count")
}

/// Codex S2b 复审 MUST-FIX 1：`MemoryDatabase::new` 开着 SQLite URI 解析，`file:` URI 能绕过
/// 文件系统层面的同文件比较，对 data.db 开第二条不受门控的连接、在里面建记忆表。
#[test]
fn memory_db_sqlite_uri_is_refused_in_companion_mode() {
    let fx = DesktopDb::new("memory-uri");
    assert_eq!(memory_table_count(&fx.path), 0);
    let uris = [
        format!("file:{}", fx.path.display()),
        format!("file:{}?mode=rw", fx.path.display()),
        format!("FILE:{}", fx.path.display()),
    ];
    for uri in &uris {
        let health = StorageHealth::new();
        let _memory =
            open_memory_service(Path::new(uri), &fx.path, EffectiveDbMode::Follower, &health);
        assert!(health.is_degraded(), "{uri} refused and reported");
    }
    assert_eq!(
        memory_table_count(&fx.path),
        0,
        "no memory tables in data.db"
    );
}

#[test]
fn db_mode_resolution() {
    assert_eq!(DbMode::Auto.resolve(true), EffectiveDbMode::Follower);
    assert_eq!(DbMode::Auto.resolve(false), EffectiveDbMode::Migrate);
    assert_eq!(DbMode::Migrate.resolve(true), EffectiveDbMode::Migrate);
    assert_eq!(DbMode::Follower.resolve(false), EffectiveDbMode::Follower);
}

#[test]
fn companion_marker_only_accepts_one() {
    use std::ffi::OsStr;
    assert!(companion_marker_set(Some(OsStr::new("1"))));
    for value in ["0", "", "true", "yes", " 1"] {
        assert!(!companion_marker_set(Some(OsStr::new(value))), "{value:?}");
    }
    assert!(!companion_marker_set(None));
}
