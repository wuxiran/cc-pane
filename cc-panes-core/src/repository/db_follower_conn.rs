//! follower 的连接层：只读 / 读写两种打开方式。
//!
//! 两种连接都设 `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`：follower 关闭时不 checkpoint，
//! 即使它是最后一条连接，主库和 `-wal` 也保持原样（checkpoint 归桌面）。
//!
//! 读写连接平时也是 `query_only = ON`：任何写入都必须走
//! [`Database::follower_write_tx`](super::Database::follower_write_tx)，它在
//! `BEGIN IMMEDIATE` 之后重读版本、确认仍在窗口内才放行。`query_only` 只是第二道保险：
//! follower 的 `Database::connection()` 直接报错，调用方拿不到能关掉它的裸连接；
//! 注意 SQLite 在 `query_only` 下仍允许 checkpoint，所以受限句柄同样拒绝一切 PRAGMA。

use rusqlite::config::DbConfig;
use rusqlite::{Connection, DatabaseName, OpenFlags};
use std::path::Path;
use std::time::Duration;

const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

fn open_with(path: &Path, flags: OpenFlags) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        flags | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open: {e}"))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| format!("busy_timeout: {e}"))?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .map_err(|e| format!("no_ckpt_on_close: {e}"))?;
    conn.pragma_update(None, "query_only", "ON")
        .map_err(|e| format!("query_only: {e}"))?;
    Ok(conn)
}

/// `SQLITE_OPEN_READ_ONLY` 连接：不能写库，关闭时也不 checkpoint。
pub(super) fn open_read_only(path: &Path) -> Result<Connection, String> {
    open_with(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

/// 读写连接：不带 `SQLITE_OPEN_CREATE`，不改 `journal_mode`；
/// 连接级参数与 `Database::new` 相同（`synchronous`、`busy_timeout`、外键）。
/// SQLite 打不开可写句柄时会**静默**退回只读，调用方要用 [`is_read_only_handle`] 核对。
pub(super) fn open_read_write(path: &Path) -> Result<Connection, String> {
    let conn = open_with(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|e| format!("synchronous: {e}"))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| format!("foreign_keys: {e}"))?;
    Ok(conn)
}

/// 重新设 `query_only = ON` 并读回核对（`refresh_follower` 用：提交后恢复失败的句柄、
/// 或任何原因被关掉的 `query_only`，在报告读写之前都要恢复）。
pub(super) fn assert_query_only(conn: &Connection) -> Result<(), String> {
    conn.pragma_update(None, "query_only", "ON")
        .map_err(|e| format!("query_only: {e}"))?;
    let on: i64 = conn
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .map_err(|e| format!("query_only: {e}"))?;
    if on != 1 {
        return Err(format!("query_only is {on} after setting it ON"));
    }
    Ok(())
}

/// 句柄是否只读（含 SQLite 因文件不可写而静默退回只读的情况）。
pub(super) fn is_read_only_handle(conn: &Connection) -> Result<bool, String> {
    conn.is_readonly(DatabaseName::Main)
        .map_err(|e| format!("is_readonly: {e}"))
}

/// 当前 `journal_mode`（不带赋值的 pragma 只读，不切换模式）。
pub(super) fn journal_mode(conn: &Connection) -> Result<String, String> {
    conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
        .map(|mode| mode.to_ascii_lowercase())
        .map_err(|e| format!("journal_mode: {e}"))
}
