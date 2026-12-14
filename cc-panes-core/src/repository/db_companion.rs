//! 桌面随附进程（cc-panes-web 随附模式）打开 data.db 的方式（docs/123「S2b 记录」）。
//!
//! follower（[`Database::open_follower`]）不交出裸连接，而 web 用的现有仓储（24 个文件、
//! 约 200 处 `connection()`）全靠裸连接，一次改不完。S2b 的折中：
//! - 先用 follower 探测（窗口、drvfs、库不存在、空主库、非 WAL），**不迁移**；
//! - 再用 [`Database::open_companion`] 给仓储开一条普通连接：不建库、不跑迁移、
//!   不改 `journal_mode`、不走 URI 解析，打开时 `query_only = ON`；
//! - 写入由调用方门控：只读期间保持 `query_only = ON`，路由层拒绝写路由；
//!   确认可写后调用方用 [`Database::set_query_only`] 放开。
//!
//! 逐个仓储改成 `follower_read` / `follower_write_tx` 留给 S10。

use super::Database;
use crate::utils::error::AppError;
use rusqlite::config::DbConfig;
use rusqlite::{Connection, DatabaseName, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

fn coded(code: &'static str, message: String) -> AppError {
    AppError::coded_with_params(code, message, std::collections::HashMap::new())
}

impl Database {
    /// 打开一个**已存在**的 data.db 给随附进程的仓储用：不建库、不跑迁移、不建
    /// `schema_migrations`、不改 `journal_mode`；连接参数与 [`Database::new`] 相同
    /// （`synchronous=NORMAL`、`busy_timeout=5000`、外键）。
    ///
    /// - 路径必须是绝对路径、指向非空的普通文件；不加 `SQLITE_OPEN_URI`，所以
    ///   `:memory:`、`file::memory:` 之类不会被当成内存库打开（错误码 `DB_COMPANION_PATH`）；
    /// - 打开后 `query_only = ON`，调用方确认 schema 在窗口内后再用 [`Database::set_query_only`] 放开。
    pub fn open_companion(db_path: &Path) -> Result<Self, AppError> {
        if !db_path.is_absolute() {
            return Err(coded(
                "DB_COMPANION_PATH",
                format!(
                    "companion database path must be absolute: {}",
                    db_path.display()
                ),
            ));
        }
        let meta = std::fs::metadata(db_path).map_err(|e| {
            coded(
                "DB_COMPANION_PATH",
                format!("companion database {} is missing: {e}", db_path.display()),
            )
        })?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(coded(
                "DB_COMPANION_PATH",
                format!(
                    "companion database {} is not a non-empty regular file",
                    db_path.display()
                ),
            ));
        }
        let open_err = |e: String| {
            coded(
                "DB_COMPANION_OPEN_FAILED",
                format!("failed to open {}: {e}", db_path.display()),
            )
        };
        let conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| open_err(e.to_string()))?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| open_err(format!("busy_timeout: {e}")))?;
        // 与 follower 连接相同：随附连接常常是最后一条连接（桌面已退出），关闭时不得
        // checkpoint 或删 `-wal`——那等于替桌面收拾崩溃现场（Codex S2b 复审 SHOULD-FIX 5）。
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .map_err(|e| open_err(format!("no_ckpt_on_close: {e}")))?;
        conn.pragma_update(None, "query_only", "ON")
            .map_err(|e| open_err(format!("query_only: {e}")))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| open_err(format!("synchronous: {e}")))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| open_err(format!("foreign_keys: {e}")))?;
        Ok(Self {
            conn: Mutex::new(conn),
            follower: None,
        })
    }

    /// 设置并读回核对 `query_only`。follower 返回 `DB_FOLLOWER_RAW_CONNECTION`
    /// （它的写入只走 `follower_write_tx`）。
    pub fn set_query_only(&self, on: bool) -> Result<(), AppError> {
        let conn = self.connection()?;
        conn.pragma_update(None, "query_only", if on { "ON" } else { "OFF" })
            .map_err(|e| AppError::from(format!("Failed to set query_only: {e}")))?;
        let actual = query_only_of(&conn)?;
        if actual != on {
            return Err(AppError::from(format!(
                "query_only is {actual} after setting it to {on}"
            )));
        }
        Ok(())
    }

    /// 当前连接的 `query_only`。
    pub fn query_only(&self) -> Result<bool, AppError> {
        query_only_of(&*self.connection()?)
    }

    /// 主库句柄是否只读（SQLite 在文件不可写时会静默给只读句柄）。
    pub fn main_handle_is_read_only(&self) -> Result<bool, AppError> {
        self.connection()?
            .is_readonly(DatabaseName::Main)
            .map_err(|e| AppError::from(format!("is_readonly: {e}")))
    }

    /// 主库实际打开的文件（`PRAGMA database_list`）。内存库、临时库返回 `None`。
    /// 随附进程用它核对「打开的确实是 data.db 本身，而不是内存库或别的文件」。
    pub fn main_database_file(&self) -> Result<Option<PathBuf>, AppError> {
        let conn = self.connection()?;
        let file: String = conn
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name = 'main'",
                [],
                |row| row.get(0),
            )
            .map_err(|e| AppError::from(format!("database_list: {e}")))?;
        Ok((!file.is_empty()).then(|| PathBuf::from(file)))
    }
}

fn query_only_of(conn: &Connection) -> Result<bool, AppError> {
    conn.query_row("PRAGMA query_only", [], |row| row.get::<_, i64>(0))
        .map(|v| v == 1)
        .map_err(|e| AppError::from(format!("query_only: {e}")))
}

#[cfg(test)]
#[path = "db_companion_tests.rs"]
mod tests;
