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
    assert!(error.to_string().contains("drvfs"), "{error}");
}
