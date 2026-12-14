use std::path::PathBuf;

use super::*;

/// 测试用临时目录，drop 时删除。
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "cc-panes-web-db-open-{name}-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 迁到最新后把 `schema_migrations` 截到 `version`，模拟「桌面还没升级」的库。
/// 第三项是打开之前（由「桌面」连接）量出的 `schema_migrations` 行数，作为基线。
fn db_at(version: i64) -> (ScratchDir, PathBuf, i64) {
    let dir = ScratchDir::new("db");
    let path = dir.0.join("data.db");
    let db = Database::new(path.clone()).expect("migrate");
    db.connection()
        .expect("conn")
        .execute(
            "DELETE FROM schema_migrations WHERE version > ?1",
            [version],
        )
        .expect("trim");
    let baseline = migration_count(&db);
    (dir, path, baseline)
}

fn migration_count(db: &Database) -> i64 {
    db.connection()
        .expect("conn")
        .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("count")
}

fn insert_todo(db: &Database) -> Result<usize, String> {
    db.connection()
        .expect("conn")
        .execute(
            "INSERT INTO todos (id, title, created_at, updated_at) VALUES ('w', 'w', 'now', 'now')",
            [],
        )
        .map_err(|error| error.to_string())
}

#[test]
fn only_the_value_1_marks_the_desktop_companion() {
    use std::ffi::OsStr;
    assert!(companion_marker_set(Some(OsStr::new("1"))));
    assert!(!companion_marker_set(Some(OsStr::new("0"))));
    assert!(!companion_marker_set(Some(OsStr::new(""))));
    assert!(!companion_marker_set(Some(OsStr::new("true"))));
    assert!(!companion_marker_set(None));
}

/// 读完即删：web 拉起的终端会话、以及会话里手动启动的独立 web 都继承不到标记。
#[test]
fn companion_marker_is_removed_from_the_environment_once_read() {
    std::env::set_var(COMPANION_ENV, "1");
    assert!(take_companion_marker_from_env());
    assert_eq!(std::env::var_os(COMPANION_ENV), None);
    assert!(!take_companion_marker_from_env());
}

#[test]
fn auto_follows_only_as_desktop_companion() {
    assert_eq!(DbMode::Auto.resolve(true), EffectiveDbMode::Follower);
    assert_eq!(DbMode::Auto.resolve(false), EffectiveDbMode::Migrate);
}

#[test]
fn fallback_switch_forces_migrate_even_for_the_companion() {
    assert_eq!(DbMode::Migrate.resolve(true), EffectiveDbMode::Migrate);
    assert_eq!(DbMode::Migrate.resolve(false), EffectiveDbMode::Migrate);
}

#[test]
fn follower_switch_forces_follower_even_when_standalone() {
    assert_eq!(DbMode::Follower.resolve(false), EffectiveDbMode::Follower);
    assert_eq!(DbMode::Follower.resolve(true), EffectiveDbMode::Follower);
}

#[test]
fn web_window_is_exactly_the_latest_schema() {
    assert_eq!(WEB_MIN_SCHEMA_VERSION, LATEST_SCHEMA_VERSION);
}

#[test]
fn follower_mode_on_an_old_db_is_read_only_and_does_not_migrate() {
    let (_dir, path, baseline) = db_at(LATEST_SCHEMA_VERSION - 1);
    let opened =
        open_web_database(&path, EffectiveDbMode::Follower, HostPlatform::default()).expect("open");
    assert_eq!(opened.mode, EffectiveDbMode::Follower);
    assert_eq!(
        opened.access,
        FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder)
    );
    assert_eq!(
        opened.database.read_schema_version().expect("version"),
        LATEST_SCHEMA_VERSION - 1
    );
    assert_eq!(migration_count(&opened.database), baseline);
    let error = insert_todo(&opened.database).expect_err("read-only");
    assert!(error.contains("readonly"), "{error}");
}

#[test]
fn migrate_fallback_on_an_old_db_migrates_and_writes() {
    let (_dir, path, baseline) = db_at(LATEST_SCHEMA_VERSION - 1);
    let opened =
        open_web_database(&path, EffectiveDbMode::Migrate, HostPlatform::default()).expect("open");
    assert_eq!(opened.mode, EffectiveDbMode::Migrate);
    assert_eq!(opened.access, FollowerAccess::ReadWrite);
    assert_eq!(
        opened.database.read_schema_version().expect("version"),
        LATEST_SCHEMA_VERSION
    );
    assert_eq!(migration_count(&opened.database), baseline + 1);
    assert_eq!(insert_todo(&opened.database), Ok(1));
}

#[test]
fn follower_mode_on_a_current_db_reads_and_writes_without_migrating() {
    let (_dir, path, baseline) = db_at(LATEST_SCHEMA_VERSION);
    let opened =
        open_web_database(&path, EffectiveDbMode::Follower, HostPlatform::default()).expect("open");
    assert_eq!(migration_count(&opened.database), baseline);
    assert_eq!(opened.access, FollowerAccess::ReadWrite);
    assert_eq!(insert_todo(&opened.database), Ok(1));
    assert_eq!(migration_count(&opened.database), baseline);
}

#[test]
fn follower_mode_never_creates_a_missing_db_but_migrate_does() {
    let dir = ScratchDir::new("missing");
    let path = dir.0.join("data.db");
    let error = open_web_database(&path, EffectiveDbMode::Follower, HostPlatform::default())
        .err()
        .expect("missing db");
    assert!(error.to_string().contains(DB_MODE_ENV), "{error}");
    assert!(!path.exists());

    let opened =
        open_web_database(&path, EffectiveDbMode::Migrate, HostPlatform::default()).expect("open");
    assert_eq!(
        opened.database.read_schema_version().expect("version"),
        LATEST_SCHEMA_VERSION
    );
}

#[test]
fn follower_mode_refuses_drvfs() {
    let platform = HostPlatform {
        under_wsl: true,
        drvfs_mounts: Vec::new(),
    };
    let error = open_web_database(
        Path::new("/mnt/c/Users/x/.cc-panes/data.db"),
        EffectiveDbMode::Follower,
        platform,
    )
    .err()
    .expect("drvfs");
    let message = error.to_string();
    assert!(message.contains("drvfs"), "{message}");
    assert!(message.contains("native Linux storage"), "{message}");
    assert!(
        !message.contains("migrate to let cc-panes-web"),
        "drvfs must not recommend the migrate bypass: {message}"
    );
}

/// migrate 模式在 drvfs 上只告警不拒绝（独立 WSL web 读 Windows 数据目录是现有用法）。
#[test]
fn migrate_mode_on_drvfs_opens_but_flags_it() {
    let dir = ScratchDir::new("drvfs-migrate");
    let path = dir.0.join("data.db");
    let platform = HostPlatform {
        under_wsl: true,
        drvfs_mounts: vec![std::fs::canonicalize(&dir.0).expect("canon")],
    };
    let opened = open_web_database(&path, EffectiveDbMode::Migrate, platform).expect("open");
    assert!(opened.on_drvfs);
    let native = ScratchDir::new("native-migrate");
    let opened = open_web_database(
        &native.0.join("data.db"),
        EffectiveDbMode::Migrate,
        HostPlatform::default(),
    )
    .expect("open");
    assert!(!opened.on_drvfs);
}

#[test]
fn other_follower_errors_still_point_at_the_fallback_switch() {
    let dir = ScratchDir::new("missing-hint");
    let error = open_web_database(
        &dir.0.join("data.db"),
        EffectiveDbMode::Follower,
        HostPlatform::default(),
    )
    .err()
    .expect("missing");
    assert!(error.to_string().contains("=migrate to let cc-panes-web"));
}

fn digest_of(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("read")
}

#[cfg(unix)]
#[test]
fn memory_db_aliasing_data_db_is_refused_without_touching_it() {
    let (dir, data_db, _) = db_at(LATEST_SCHEMA_VERSION);
    let before = digest_of(&data_db);
    let link = dir.0.join("memory-link.db");
    std::os::unix::fs::symlink(&data_db, &link).expect("symlink");
    let hard = dir.0.join("memory-hard.db");
    std::fs::hard_link(&data_db, &hard).expect("hard link");
    for alias in [
        data_db.clone(),
        link.clone(),
        hard.clone(),
        dir.0.join("sub").join("..").join("data.db"),
    ] {
        if alias.to_string_lossy().contains("sub") {
            std::fs::create_dir_all(dir.0.join("sub")).expect("sub");
        }
        let health = StorageHealth::new();
        let _memory = open_memory_service(&alias, &data_db, &health);
        assert!(health.is_degraded(), "{} must be refused", alias.display());
    }
    assert_eq!(digest_of(&data_db), before, "data.db was modified");
}

#[test]
fn a_separate_memory_db_opens_normally() {
    let (dir, data_db, _) = db_at(LATEST_SCHEMA_VERSION);
    let memory = dir.0.join("memory.db");
    let health = StorageHealth::new();
    let _memory = open_memory_service(&memory, &data_db, &health);
    assert!(!health.is_degraded());
    assert!(memory.exists());
    assert!(!same_file(&memory, &data_db));
    assert!(same_file(&data_db, &data_db));
}

/// 还不存在的记忆库路径按父目录解析：`sub/../memory.db` 与 `memory.db` 是同一个位置。
#[test]
fn same_file_resolves_paths_that_do_not_exist_yet() {
    let dir = ScratchDir::new("same-file");
    std::fs::create_dir_all(dir.0.join("sub")).expect("sub");
    let direct = dir.0.join("memory.db");
    let dotted = dir.0.join("sub").join("..").join("memory.db");
    assert!(same_file(&direct, &dotted));
    assert!(!same_file(&direct, &dir.0.join("other.db")));
    assert!(!same_file(
        &direct,
        &dir.0.join("missing-dir").join("memory.db")
    ));
}
