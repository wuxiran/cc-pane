use crate::utils::error::AppError;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tracing::error;

mod migration_runner;
mod migrations;

use migrations::MIGRATIONS;

#[path = "db_access.rs"]
mod access;
pub use access::{DbRead, DbStatement, DbWrite, FromDbAccess, TxOutcome};
#[path = "db_companion.rs"]
mod companion;
#[path = "db_follower.rs"]
mod follower;
#[cfg(test)]
pub(crate) use follower::fail_restore_once;
pub use follower::{
    daemon_follower_window, parse_drvfs_mounts, FollowerAccess, FollowerDatabase,
    FollowerOpenError, FollowerOptions, FollowerReader, FollowerStatus, FollowerTx,
    FollowerWriteError, HostPlatform, ReadOnlyReason, SchemaPosition, WhenOlder,
    DAEMON_FOLLOWER_MIN_SCHEMA_VERSION, LATEST_SCHEMA_VERSION,
};

/// 数据库连接管理
pub struct Database {
    conn: Mutex<Connection>,
    /// follower 打开时的窗口与当前权限（`Database::new` / 内存库为 `None`）。
    follower: Option<follower::FollowerState>,
}

impl Database {
    /// 创建新的数据库连接
    pub fn new(db_path: PathBuf) -> Result<Self, AppError> {
        // 确保目录存在
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                error!(path = %parent.display(), err = %e, "Failed to create database directory");
                AppError::from(format!("Failed to create database directory: {}", e))
            })?;
        }

        let conn = Connection::open(&db_path).map_err(|e| {
            error!(path = %db_path.display(), err = %e, "Failed to open database");
            AppError::from(format!("Failed to open database: {}", e))
        })?;

        // WAL 模式：提升读写并发性能，减少写锁等待。
        // `journal_mode` pragma 会返回结果行，必须通过 query_row 读取。
        conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|e| {
            error!(err = %e, "Failed to enable WAL mode");
            AppError::from(format!("Failed to enable WAL mode: {}", e))
        })?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| {
                error!(err = %e, "Failed to set synchronous pragma");
                AppError::from(format!("Failed to set synchronous pragma: {}", e))
            })?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| {
                error!(err = %e, "Failed to set busy timeout");
                AppError::from(format!("Failed to set busy timeout: {}", e))
            })?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| AppError::from(format!("Failed to enable foreign keys: {e}")))?;

        Self::run_migrations(&conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
            follower: None,
        })
    }

    /// 降级到内存数据库（磁盘数据库失败时的 fallback）
    pub fn new_fallback() -> Result<Self, AppError> {
        let conn = Connection::open_in_memory().map_err(|e| {
            error!(err = %e, "Failed to create fallback in-memory database");
            AppError::from(format!(
                "Failed to create fallback in-memory database: {}",
                e
            ))
        })?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| AppError::from(format!("Failed to enable foreign keys: {e}")))?;
        Self::run_migrations(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            follower: None,
        })
    }

    /// 创建内存数据库（用于测试）
    #[cfg(test)]
    pub fn new_in_memory() -> Result<Self, AppError> {
        Self::new_fallback()
    }

    /// 获取数据库连接的可变引用
    ///
    /// follower（[`Database::open_follower`]）一律返回 `DB_FOLLOWER_RAW_CONNECTION`：
    /// 裸连接能关掉 `query_only` 绕过窗口检查。follower 只能经 `follower_read` /
    /// `follower_write_tx` 访问。
    pub fn connection(&self) -> Result<MutexGuard<'_, Connection>, AppError> {
        if self.follower.is_some() {
            return Err(AppError::coded_with_params(
                "DB_FOLLOWER_RAW_CONNECTION",
                "follower databases do not hand out the raw connection; \
                 use follower_read / follower_write_tx"
                    .to_string(),
                std::collections::HashMap::new(),
            ));
        }
        self.conn.lock().map_err(|_| {
            error!("Database lock poisoned");
            AppError::from("Database lock poisoned")
        })
    }
}

#[cfg(test)]
#[path = "db_tests.rs"]
mod tests;
