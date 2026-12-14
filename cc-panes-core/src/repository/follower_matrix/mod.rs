//! S8b-R 的仓储矩阵测试（docs/123 §8.4a）：同一组代表性操作分别跑在主库（桌面）和 follower
//! （daemon）`Database` 上，结果必须相同。库都在临时目录里，不碰真实数据目录、不绑端口。
//!
//! - 主库：`Database::new`（迁移到最新）。
//! - follower：先用 `Database::new` 建好并迁移一个库文件（相当于桌面已经跑过），关掉，
//!   再 `Database::open_follower(path, daemon_follower_window())` 打开。另留一条桌面连接
//!   （`desktop`）在同一文件上，用来核对 follower 写进去的东西、或在测试里模拟桌面迁移。

use super::{daemon_follower_window, Database, FollowerAccess, LATEST_SCHEMA_VERSION};
use std::sync::Arc;
use tempfile::TempDir;

mod access;
mod ai_panel;
mod guard;
mod history;
mod mcp_stats;
mod plan;
mod project;
mod r1;
mod runner;
mod session_restore;
mod spec;
mod task_binding;
mod task_queue;
mod todo;
mod workbench;
mod workflow;

/// 一个被测的库：主库或 follower。
pub(super) struct Side {
    pub label: &'static str,
    pub db: Arc<Database>,
    /// 同一文件上的桌面连接（主库时就是 `db` 本身）。
    pub desktop: Arc<Database>,
    dir: TempDir,
}

impl Side {
    pub fn is_follower(&self) -> bool {
        self.db.follower_status().is_some()
    }

    /// 库文件路径（给测试另开一条外部连接用）。
    pub fn desktop_path(&self) -> std::path::PathBuf {
        self.dir.path().join("data.db")
    }
}

pub(super) fn leader() -> Side {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::new(dir.path().join("data.db")).unwrap());
    Side {
        label: "leader",
        desktop: db.clone(),
        db,
        dir,
    }
}

pub(super) fn follower() -> Side {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.db");
    drop(Database::new(path.clone()).unwrap());
    let opened = Database::open_follower(&path, daemon_follower_window()).unwrap();
    assert_eq!(opened.access, FollowerAccess::ReadWrite);
    let desktop = Arc::new(Database::new(path).unwrap());
    Side {
        label: "follower",
        db: Arc::new(opened.database),
        desktop,
        dir,
    }
}

/// 对主库和 follower 各跑一遍 `test`（各自一个新库）。
pub(super) fn on_both(test: impl Fn(&Side)) {
    for side in [leader(), follower()] {
        test(&side);
    }
}

/// 让桌面把库「迁」到比 daemon 窗口更新的版本（只写一行 `schema_migrations`）。
pub(super) fn desktop_moves_past_window(side: &Side) {
    side.desktop
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO schema_migrations (version, description) VALUES (?1, 'newer desktop')",
            [LATEST_SCHEMA_VERSION + 1],
        )
        .unwrap();
}
