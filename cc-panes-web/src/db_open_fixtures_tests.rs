use std::path::{Path, PathBuf};

use cc_panes_core::repository::{Database, LATEST_SCHEMA_VERSION};

/// 临时目录 + 里面一个桌面迁到最新的 data.db。`Drop` 时删目录。
pub struct DesktopDb {
    pub root: PathBuf,
    pub path: PathBuf,
}

impl Drop for DesktopDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl DesktopDb {
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "cc-panes-web-db-{name}-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&root).expect("root");
        let root = std::fs::canonicalize(root).expect("canonical root");
        let path = root.join("data.db");
        drop(Database::new(path.clone()).expect("desktop db"));
        Self { root, path }
    }

    /// 「桌面还没升级完」：删掉最新一行迁移记录。
    pub fn older(name: &str) -> Self {
        let db = Self::new(name);
        set_version(&db.path, LATEST_SCHEMA_VERSION - 1);
        db
    }
}

/// 桌面把库的 `MAX(version)` 改成 `version`：删掉更高的记录、补上这一行
/// （高于最新时模拟更新的桌面迁过）。
pub fn set_version(path: &Path, version: i64) {
    let conn = desktop_connection(path);
    conn.connection()
        .expect("conn")
        .execute(
            "DELETE FROM schema_migrations WHERE version > ?1",
            [version],
        )
        .expect("trim");
    conn.connection()
        .expect("conn")
        .execute(
            "INSERT OR IGNORE INTO schema_migrations (version, description) VALUES (?1, 'test')",
            [version],
        )
        .expect("set version");
}

/// 桌面侧的一条独立连接（不跑迁移，不门控）。
fn desktop_connection(path: &Path) -> Database {
    let db = Database::open_companion(path).expect("desktop-side connection");
    db.set_query_only(false).expect("writable");
    db
}
