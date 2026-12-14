//! follower 的连接层：只读 / 读写两种打开方式，以及读写连接上的窗口守卫。
//!
//! **窗口守卫**：读写 follower 在打开时给 main 库每张普通表装 `INSERT`/`UPDATE`/`DELETE`
//! 三个 TEMP 触发器，写入前在同一语句、同一事务里查 `MAX(schema_migrations.version)`，
//! 不在窗口内就 `RAISE(ABORT, SCHEMA_OUT_OF_WINDOW_MARKER)`。
//! - 触发器只建在本连接的 temp 库里，不写 data.db；
//! - 它在写语句已经拿到写锁之后执行（WAL 下写事务一定基于最新快照），所以
//!   「follower 读到 V52 → 桌面迁到 V53 → follower 接着写」这条竞态被关在事务里，
//!   不依赖定时重查。

use rusqlite::{Connection, OpenFlags};
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::Duration;

/// 窗口守卫拒绝写入时的错误文本（会出现在 SQLite 报错里）。
pub const SCHEMA_OUT_OF_WINDOW_MARKER: &str = "CCPANES_SCHEMA_OUT_OF_WINDOW";

const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// `SQLITE_OPEN_READ_ONLY` 连接：不能写库，关闭时也不会 checkpoint WAL。
/// 另设 `query_only` 作为第二道保险。
pub(super) fn open_read_only(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open read-only: {e}"))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| format!("busy_timeout: {e}"))?;
    conn.pragma_update(None, "query_only", "ON")
        .map_err(|e| format!("query_only: {e}"))?;
    Ok(conn)
}

/// 读写连接：不带 `SQLITE_OPEN_CREATE`，不改 `journal_mode`；
/// 连接级参数与 `Database::new` 相同（`synchronous`、`busy_timeout`、外键），再装窗口守卫。
pub(super) fn open_read_write(
    path: &Path,
    window: &RangeInclusive<i64>,
) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open read-write: {e}"))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| format!("busy_timeout: {e}"))?;
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|e| format!("synchronous: {e}"))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| format!("foreign_keys: {e}"))?;
    install_window_guard(&conn, window)?;
    Ok(conn)
}

/// 当前 `journal_mode`（不带赋值的 pragma 只读，不切换模式）。
pub(super) fn journal_mode(conn: &Connection) -> Result<String, String> {
    conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
        .map(|mode| mode.to_ascii_lowercase())
        .map_err(|e| format!("journal_mode: {e}"))
}

fn install_window_guard(conn: &Connection, window: &RangeInclusive<i64>) -> Result<(), String> {
    let tables: Vec<String> = {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM main.sqlite_master
                  WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
                    AND COALESCE(sql, '') NOT LIKE 'CREATE VIRTUAL TABLE%'
                  ORDER BY name",
            )
            .map_err(|e| format!("list tables: {e}"))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("list tables: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("list tables: {e}"))?
    };
    let mut sql = String::new();
    for (index, table) in tables.iter().enumerate() {
        let quoted = table.replace('"', "\"\"");
        for op in ["INSERT", "UPDATE", "DELETE"] {
            sql.push_str(&format!(
                "CREATE TEMP TRIGGER IF NOT EXISTS ccpanes_follower_guard_{index}_{op} \
                 BEFORE {op} ON main.\"{quoted}\" BEGIN \
                 SELECT RAISE(ABORT, '{SCHEMA_OUT_OF_WINDOW_MARKER}') \
                 WHERE (SELECT COALESCE(MAX(version), 0) FROM main.schema_migrations) \
                 NOT BETWEEN {min} AND {max}; END;\n",
                min = window.start(),
                max = window.end(),
            ));
        }
    }
    conn.execute_batch(&sql)
        .map_err(|e| format!("install window guard: {e}"))
}
