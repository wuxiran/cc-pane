//! follower 交给调用方的受限句柄：[`FollowerReader`]（只读）和 [`FollowerTx`]（写事务内）。
//!
//! 两者都**不**解引用成 `Connection`，只暴露单条语句的执行 / 查询；每条 SQL 先过
//! `db_follower_sql` 的闸门（拒 PRAGMA、ATTACH、事务控制、DDL、多语句、`OR ROLLBACK` /
//! `OR FAIL`）。写句柄每条语句之后检查 `is_autocommit()`：外层事务被提前结束（例如 schema 里
//! 带 `RAISE(ROLLBACK)` 的触发器）时，句柄作废，之后的语句一律拒绝，`follower_write_tx`
//! 返回 `TransactionEnded`。
//!
//! 同一线程上的重入（回调里再调 `follower_write_tx` / `follower_read` / `refresh_follower`）
//! 由线程局部的登记表检出并返回类型化错误，不会在 `Database::conn` 上自锁死。
//!
//! 句柄内的重入（Codex 第四轮）：rusqlite 在语句操作**里面**转换参数（`ToSql`）、调用行映射
//! 闭包，这两处的用户代码能在外层检查之后、SQLite 执行之前再用同一个句柄跑语句。每个句柄
//! 同一时刻只允许一个语句操作（`busy` 标志 + 随 `Drop` 复位的 [`OperationGuard`]），
//! 嵌套调用返回 `DB_FOLLOWER_REENTRANT`，不执行。

use super::sql::{self, SqlRejection, READ_KEYWORDS, WRITE_KEYWORDS};
use crate::repository::Database;
use crate::utils::error::AppError;
use rusqlite::{Connection, OptionalExtension, Params, Row, Statement};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub(super) const SQL_REJECTED: &str = "DB_FOLLOWER_SQL_REJECTED";
pub(super) const TX_ENDED: &str = "DB_FOLLOWER_TX_ENDED";
pub(super) const REENTRANT: &str = "DB_FOLLOWER_REENTRANT";

thread_local! {
    /// 本线程上正在回调里的 follower（按 `Database` 地址）。
    static ACTIVE: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// 登记「本线程正在这个 follower 的回调里」；离开作用域（含 panic 展开）时注销。
pub(super) struct ReentryGuard(usize);

impl ReentryGuard {
    /// 已经登记过（重入）时返回 `None`。
    pub(super) fn enter(db: &Database) -> Option<Self> {
        let key = db as *const Database as usize;
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            if active.contains(&key) {
                return None;
            }
            active.push(key);
            Some(Self(key))
        })
    }
}

impl Drop for ReentryGuard {
    fn drop(&mut self) {
        ACTIVE.with(|active| active.borrow_mut().retain(|key| *key != self.0));
    }
}

/// 只读句柄（[`Database::follower_read`]）：只能跑单条 `SELECT` / `WITH` / `VALUES`，
/// 且 SQLite 认定语句只读（`sqlite3_stmt_readonly`）。
pub struct FollowerReader<'a> {
    conn: &'a Connection,
    busy: Cell<bool>,
}

/// 写事务句柄（[`Database::follower_write_tx`]）：单条 DML / 查询，事务被提前结束后作废。
pub struct FollowerTx<'a> {
    conn: &'a Connection,
    ended: Cell<bool>,
    busy: Cell<bool>,
}

/// 句柄上「正在执行一个语句操作」的标记；离开作用域（含 panic 展开）时复位。
struct OperationGuard<'h>(&'h Cell<bool>);

impl<'h> OperationGuard<'h> {
    /// 已有语句操作在进行（嵌套调用）时返回 `DB_FOLLOWER_REENTRANT`。
    fn enter(busy: &'h Cell<bool>) -> Result<Self, AppError> {
        if busy.replace(true) {
            return Err(AppError::coded_with_params(
                REENTRANT,
                "nested statement on a follower handle (from a ToSql or row-mapping callback)"
                    .to_string(),
                HashMap::new(),
            ));
        }
        Ok(Self(busy))
    }
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl<'a> FollowerReader<'a> {
    pub(super) fn new(conn: &'a Connection) -> Self {
        Self {
            conn,
            busy: Cell::new(false),
        }
    }

    pub fn query_row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, AppError> {
        let _op = OperationGuard::enter(&self.busy)?;
        let mut stmt = prepare_read(self.conn, sql)?;
        stmt.query_row(params, map).map_err(sqlite)
    }

    pub fn query_row_optional<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, AppError> {
        let _op = OperationGuard::enter(&self.busy)?;
        let mut stmt = prepare_read(self.conn, sql)?;
        stmt.query_row(params, map).optional().map_err(sqlite)
    }

    pub fn query_rows<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, AppError> {
        let _op = OperationGuard::enter(&self.busy)?;
        let mut stmt = prepare_read(self.conn, sql)?;
        let rows = stmt.query_map(params, map).map_err(sqlite)?;
        rows.collect::<rusqlite::Result<Vec<T>>>().map_err(sqlite)
    }

    /// 仓储访问层（`db_access`）用：同样的闸门和忙标志，但把 SQLite 的错误原样交回
    /// （调用方要分辨 `QueryReturnedNoRows` 等），闸门 / 重入错误包成
    /// [`gate_error`]（`rusqlite::Error::UserFunctionError` 里装 `AppError`）。
    /// 交给 `op` 的语句只读（`sqlite3_stmt_readonly`）；它拿不到连接。
    pub(crate) fn with_statement_raw<T>(
        &self,
        sql: &str,
        op: impl FnOnce(&mut Statement<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let _op = OperationGuard::enter(&self.busy).map_err(gate_error)?;
        let mut stmt = prepare_read(self.conn, sql).map_err(gate_error)?;
        op(&mut stmt)
    }

    /// `PRAGMA main.data_version`（固定语句，不经闸门；只读、无副作用），
    /// 供分页查询判定快照是否变化。
    pub(crate) fn data_version(&self) -> rusqlite::Result<i64> {
        let _op = OperationGuard::enter(&self.busy).map_err(gate_error)?;
        data_version(self.conn)
    }

    pub(crate) fn total_changes(&self) -> u64 {
        self.conn.total_changes()
    }

    /// 仓储访问层用：预备一条只读语句交给调用方持有。持有期间句柄的忙标志一直置位，
    /// 同一句柄上的其他语句返回 `DB_FOLLOWER_REENTRANT`。
    pub(crate) fn prepare_held(&self, sql: &str) -> rusqlite::Result<HeldStatement<'_>> {
        let op = OperationGuard::enter(&self.busy).map_err(gate_error)?;
        let stmt = prepare_read(self.conn, sql).map_err(gate_error)?;
        Ok(HeldStatement { stmt, _op: op })
    }
}

/// 调用方持有的只读语句（[`FollowerReader::prepare_held`] / [`FollowerTx::prepare_held`]）：
/// 语句先于忙标志释放。只读语句（`sqlite3_stmt_readonly`）不会结束外层事务。
pub(crate) struct HeldStatement<'h> {
    stmt: Statement<'h>,
    _op: OperationGuard<'h>,
}

impl<'h> std::ops::Deref for HeldStatement<'h> {
    type Target = Statement<'h>;

    fn deref(&self) -> &Statement<'h> {
        &self.stmt
    }
}

impl std::ops::DerefMut for HeldStatement<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.stmt
    }
}

impl<'a> FollowerTx<'a> {
    pub(super) fn new(conn: &'a Connection) -> Self {
        Self {
            conn,
            ended: Cell::new(false),
            busy: Cell::new(false),
        }
    }

    /// 外层事务是否已被提前结束（结束后句柄作废）。
    pub(super) fn ended(&self) -> bool {
        self.ended.get() || self.conn.is_autocommit()
    }

    /// 执行一条 `INSERT` / `REPLACE` / `UPDATE` / `DELETE`（或查询），返回影响行数。
    pub fn execute<P: Params>(&self, sql: &str, params: P) -> Result<usize, AppError> {
        self.run(sql, |stmt| stmt.execute(params))
    }

    pub fn query_row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, AppError> {
        self.run(sql, |stmt| stmt.query_row(params, map))
    }

    pub fn query_row_optional<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, AppError> {
        self.run(sql, |stmt| stmt.query_row(params, map).optional())
    }

    pub fn query_rows<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, AppError> {
        self.run(sql, |stmt| {
            stmt.query_map(params, map)?
                .collect::<rusqlite::Result<Vec<T>>>()
        })
    }

    pub fn last_insert_rowid(&self) -> i64 {
        self.conn.last_insert_rowid()
    }

    /// 上一条语句改动的行数（`sqlite3_changes`）。
    pub fn changes(&self) -> u64 {
        self.conn.changes()
    }

    fn run<T>(
        &self,
        sql: &str,
        op: impl FnOnce(&mut Statement<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, AppError> {
        self.with_statement_raw(sql, op).map_err(from_raw)
    }

    /// 仓储访问层（`db_access`）用：闸门、忙标志、事务提前结束的检查与 [`Self::execute`]
    /// 等相同，但 SQLite 的错误原样交回，闸门 / 重入 / 事务结束错误包成 [`gate_error`]。
    /// `op` 返回后（含出错）检查 `is_autocommit()`：事务已结束则句柄作废。
    pub(crate) fn with_statement_raw<T>(
        &self,
        sql: &str,
        op: impl FnOnce(&mut Statement<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let _op = OperationGuard::enter(&self.busy).map_err(gate_error)?;
        if self.ended() {
            self.ended.set(true);
            return Err(gate_error(tx_ended()));
        }
        sql::check(sql, WRITE_KEYWORDS)
            .map_err(rejected)
            .map_err(gate_error)?;
        let result = self.conn.prepare(sql).and_then(|mut stmt| op(&mut stmt));
        if self.conn.is_autocommit() {
            self.ended.set(true);
            return Err(gate_error(tx_ended()));
        }
        result
    }
}

impl FollowerTx<'_> {
    /// 同 [`FollowerReader::data_version`]。
    pub(crate) fn data_version(&self) -> rusqlite::Result<i64> {
        let _op = OperationGuard::enter(&self.busy).map_err(gate_error)?;
        data_version(self.conn)
    }

    pub(crate) fn total_changes(&self) -> u64 {
        self.conn.total_changes()
    }

    /// 仓储访问层用：写事务里预备一条**只读**语句交给调用方持有（同读句柄的闸门与只读检查）。
    /// 写语句只能走 [`Self::with_statement_raw`]，每条之后检查事务是否已结束。
    pub(crate) fn prepare_held(&self, sql: &str) -> rusqlite::Result<HeldStatement<'_>> {
        let op = OperationGuard::enter(&self.busy).map_err(gate_error)?;
        if self.ended() {
            self.ended.set(true);
            return Err(gate_error(tx_ended()));
        }
        let stmt = prepare_read(self.conn, sql).map_err(gate_error)?;
        Ok(HeldStatement { stmt, _op: op })
    }
}

fn data_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA main.data_version", [], |row| row.get(0))
}

/// 闸门 / 重入 / 事务结束这类 follower 自己的错误，放进 `rusqlite::Error` 交给只认
/// `rusqlite::Result` 的仓储代码；`AppError::from(rusqlite::Error)` 会原样取回（保留错误码）。
pub(crate) fn gate_error(error: AppError) -> rusqlite::Error {
    rusqlite::Error::UserFunctionError(Box::new(error))
}

/// [`gate_error`] 的反向：包着的 `AppError` 原样取回，其余 SQLite 错误同 [`sqlite`]。
fn from_raw(error: rusqlite::Error) -> AppError {
    match error {
        rusqlite::Error::UserFunctionError(inner) => match inner.downcast::<AppError>() {
            Ok(app) => *app,
            Err(other) => sqlite(rusqlite::Error::UserFunctionError(other)),
        },
        other => sqlite(other),
    }
}

fn prepare_read<'c>(conn: &'c Connection, sql: &str) -> Result<Statement<'c>, AppError> {
    sql::check(sql, READ_KEYWORDS).map_err(rejected)?;
    let stmt = conn.prepare(sql).map_err(sqlite)?;
    if !stmt.readonly() {
        return Err(rejected(SqlRejection::Keyword(
            "non-read-only statement".to_string(),
        )));
    }
    Ok(stmt)
}

fn sqlite(error: rusqlite::Error) -> AppError {
    AppError::from(error.to_string())
}

fn rejected(reason: SqlRejection) -> AppError {
    AppError::coded_with_params(
        SQL_REJECTED,
        format!("SQL rejected on follower connection: {reason}"),
        HashMap::new(),
    )
}

fn tx_ended() -> AppError {
    AppError::coded_with_params(
        TX_ENDED,
        "the follower write transaction ended early; no further statements are allowed".to_string(),
        HashMap::new(),
    )
}
