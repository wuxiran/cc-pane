//! 仓储访问层（docs/123 §8.4a，S8b-R）：同一段仓储代码挂在主库（桌面）和 follower（daemon）上。
//!
//! - [`Database::read`]：主库 = 直接拿连接锁（与原来的 `connection()` 相同）；follower =
//!   [`Database::follower_read`]，回调拿到受闸门约束的只读句柄。
//! - [`Database::write`]：主库 = 连接锁 + 自动提交，**与原来逐条 `execute` 完全相同**（不额外开事务）；
//!   follower = [`Database::follower_write_tx`]，整个回调是一个 `BEGIN IMMEDIATE` 事务，事务内重查窗口。
//! - [`Database::write_tx`]：原来自己开事务的仓储方法用它。主库 = 同样行为（`behavior`）的
//!   `Transaction`，回调 `Ok` 提交、`Err` 回滚；follower 同 `write`。
//! - [`Database::write_tx_outcome`]：同 `write_tx`，回调可以返回 [`TxOutcome::Rollback`]——
//!   原来「提前 `return Ok` 而不提交」（事务随 drop 回滚）的路径用它，两边都回滚。
//!
//! 句柄 [`DbRead`] / [`DbWrite`] 只暴露单条语句、**单次执行**的操作（Codex S8b-R 第一轮第 1 条：
//! 交出可重复执行的写语句，回调就能在触发器 `RAISE(ROLLBACK)` 结束事务之后再执行一次、
//! 在自动提交下写进库）。能交出语句的 `prepare` / `with_statement` 只收只读语句。返回 `rusqlite::Result`，仓储里匹配
//! `QueryReturnedNoRows`、`.optional()`、`e.to_string()` 的写法照旧可用。主库上它们直接转给
//! `Connection`（同一条 SQL、同一个参数），follower 上经 `FollowerReader` / `FollowerTx`
//! 的闸门；闸门 / 重入 / 事务结束错误包在 `UserFunctionError` 里，`AppError::from` 取回错误码。
//!
//! follower 的不变量照旧：句柄不交出 `Connection`；回调里再调同一个库的 `read` / `write`
//! 返回 `DB_FOLLOWER_REENTRANT`（主库上同样的嵌套会在连接锁上自锁死，所以现有仓储本来就不这么写）；
//! 回调里不得做非 DB 副作用（写文件、杀进程、发通知），follower 的事务回滚不了它们。

use super::follower::{FollowerReader, FollowerTx, HeldStatement};
use super::Database;
use crate::utils::error::AppError;
use rusqlite::{Connection, Params, Row, Statement, TransactionBehavior};
use tracing::warn;

/// 仓储方法自己的错误类型如何承载访问层的错误（拿不到连接、follower 拒绝写入等）。
pub trait FromDbAccess {
    fn from_db_access(error: AppError) -> Self;
}

impl FromDbAccess for AppError {
    fn from_db_access(error: AppError) -> Self {
        error
    }
}

/// 仓储里大量 `Result<_, String>`：与原来的 `.map_err(|e| e.to_string())` 相同。
impl FromDbAccess for String {
    fn from_db_access(error: AppError) -> Self {
        error.to_string()
    }
}

impl FromDbAccess for anyhow::Error {
    fn from_db_access(error: AppError) -> Self {
        anyhow::Error::new(error)
    }
}

#[derive(Clone, Copy)]
enum Inner<'a> {
    Leader(&'a Connection),
    Reader(&'a FollowerReader<'a>),
    Tx(&'a FollowerTx<'a>),
}

/// 只读句柄（也是 [`DbWrite`] 的读面）。
pub struct DbRead<'a> {
    inner: Inner<'a>,
    /// follower 的连接世代（只在 `read_snapshot` 里取，与查询同一把连接锁）；主库为 `None`。
    generation: Option<u64>,
}

/// 写句柄：主库连接（自动提交或 `write_tx` 的事务内），或 follower 的写事务。
pub struct DbWrite<'a> {
    read: DbRead<'a>,
}

impl<'a> std::ops::Deref for DbWrite<'a> {
    type Target = DbRead<'a>;

    fn deref(&self) -> &DbRead<'a> {
        &self.read
    }
}

impl<'a> DbRead<'a> {
    fn new(inner: Inner<'a>) -> Self {
        Self {
            inner,
            generation: None,
        }
    }
}

impl<'a> DbWrite<'a> {
    fn new(inner: Inner<'a>) -> Self {
        Self {
            read: DbRead::new(inner),
        }
    }
}

/// [`Database::write_tx_outcome`] 的回调结果：提交，或回滚后照样把值交回调用方。
pub enum TxOutcome<T> {
    Commit(T),
    Rollback(T),
}

/// [`DbRead::prepare`] 交出的只读语句；解引用成 `rusqlite::Statement`。
pub struct DbStatement<'h>(HeldInner<'h>);

enum HeldInner<'h> {
    Leader(Statement<'h>),
    Follower(HeldStatement<'h>),
}

impl<'h> std::ops::Deref for DbStatement<'h> {
    type Target = Statement<'h>;

    fn deref(&self) -> &Statement<'h> {
        match &self.0 {
            HeldInner::Leader(stmt) => stmt,
            HeldInner::Follower(held) => held,
        }
    }
}

impl std::ops::DerefMut for DbStatement<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match &mut self.0 {
            HeldInner::Leader(stmt) => stmt,
            HeldInner::Follower(held) => held,
        }
    }
}

fn write_through_prepare(sql: &str) -> rusqlite::Error {
    super::follower::gate_error(AppError::coded(
        WRITE_THROUGH_PREPARE,
        format!("only read-only statements can be prepared or handed out: {sql}"),
    ))
}

impl DbRead<'_> {
    /// 预备一条**只读**语句（`SELECT` 等，`sqlite3_stmt_readonly`）交给调用方持有，
    /// 用法同 `Connection::prepare`。写语句用 [`DbWrite::execute`] / [`Self::query_row`] /
    /// [`Self::query_rows`]：follower 要在每次执行之后检查事务是否已被提前结束，交出去的语句做不到。
    ///
    /// follower 上持有期间句柄的忙标志一直置位：同一回调里在它释放前再跑别的语句返回
    /// `DB_FOLLOWER_REENTRANT`，先让语句离开作用域。主库上只多一道只读检查，SQL 不变。
    pub fn prepare(&self, sql: &str) -> rusqlite::Result<DbStatement<'_>> {
        match self.inner {
            Inner::Leader(conn) => {
                let stmt = conn.prepare(sql)?;
                if !stmt.readonly() {
                    return Err(write_through_prepare(sql));
                }
                Ok(DbStatement(HeldInner::Leader(stmt)))
            }
            Inner::Reader(reader) => reader
                .prepare_held(sql)
                .map(|held| DbStatement(HeldInner::Follower(held))),
            Inner::Tx(tx) => tx
                .prepare_held(sql)
                .map(|held| DbStatement(HeldInner::Follower(held))),
        }
    }

    /// 预备一条**只读**语句交给 `op`（同 [`Self::prepare`]，用完即放）。`op` 拿不到连接。
    pub fn with_statement<T>(
        &self,
        sql: &str,
        op: impl FnOnce(&mut Statement<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let mut stmt = self.prepare(sql)?;
        op(&mut stmt)
    }

    /// 一条语句、**一次执行**：`op` 只由本模块给出（`query_row` / `query_map` / `execute`），
    /// 不交给仓储。follower 写事务里允许 DML（含 `RETURNING`），执行后立刻检查事务是否已结束。
    fn run_once<T>(
        &self,
        sql: &str,
        op: impl FnOnce(&mut Statement<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        match self.inner {
            Inner::Leader(conn) => {
                let mut stmt = conn.prepare(sql)?;
                op(&mut stmt)
            }
            Inner::Reader(reader) => reader.with_statement_raw(sql, op),
            Inner::Tx(tx) => tx.with_statement_raw(sql, op),
        }
    }

    /// `PRAGMA main.data_version`：其他连接提交过就会变（分页快照的版本号）。
    pub fn data_version(&self) -> rusqlite::Result<i64> {
        match self.inner {
            Inner::Leader(conn) => conn.query_row("PRAGMA main.data_version", [], |row| row.get(0)),
            Inner::Reader(reader) => reader.data_version(),
            Inner::Tx(tx) => tx.data_version(),
        }
    }

    /// 同 `Connection::total_changes`（本连接累计改动的行数）。
    pub fn total_changes(&self) -> u64 {
        match self.inner {
            Inner::Leader(conn) => conn.total_changes(),
            Inner::Reader(reader) => reader.total_changes(),
            Inner::Tx(tx) => tx.total_changes(),
        }
    }

    /// follower 的连接世代（`read_snapshot` 里才有）；主库为 `None`。
    pub fn connection_generation(&self) -> Option<u64> {
        self.generation
    }

    /// 同 `Connection::query_row`（写事务里可以是 `UPDATE … RETURNING`）。
    pub fn query_row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        match self.inner {
            Inner::Leader(conn) => conn.query_row(sql, params, map),
            _ => self.run_once(sql, |stmt| stmt.query_row(params, map)),
        }
    }

    /// `prepare` + `query_map` + 收集，一次执行；任一行出错即返回该错误。
    /// 写事务里可以是 `INSERT … RETURNING`。
    pub fn query_rows<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        self.run_once(sql, |stmt| {
            stmt.query_map(params, map)?
                .collect::<rusqlite::Result<Vec<T>>>()
        })
    }
}

impl DbWrite<'_> {
    /// 同 `Connection::execute`。
    pub fn execute<P: Params>(&self, sql: &str, params: P) -> rusqlite::Result<usize> {
        match self.read.inner {
            Inner::Leader(conn) => conn.execute(sql, params),
            _ => self.run_once(sql, |stmt| stmt.execute(params)),
        }
    }

    /// 同 `Connection::execute_batch`，**只在主库上可用**：follower 的闸门拒绝多语句、DDL、
    /// 事务控制，这里直接返回 `DB_FOLLOWER_SQL_REJECTED`，不碰连接。用到它的仓储方法要在
    /// follower 上另走一条单语句 DML 的路径。
    pub fn execute_batch(&self, sql: &str) -> rusqlite::Result<()> {
        match self.read.inner {
            Inner::Leader(conn) => conn.execute_batch(sql),
            _ => Err(super::follower::gate_error(AppError::coded(
                "DB_FOLLOWER_SQL_REJECTED",
                "execute_batch is not available on a follower",
            ))),
        }
    }

    /// 同 `Connection::last_insert_rowid`。
    pub fn last_insert_rowid(&self) -> i64 {
        match self.read.inner {
            Inner::Leader(conn) => conn.last_insert_rowid(),
            Inner::Tx(tx) => tx.last_insert_rowid(),
            Inner::Reader(_) => unreachable!("DbWrite never wraps a follower reader"),
        }
    }

    /// 同 `Connection::changes`。
    pub fn changes(&self) -> u64 {
        match self.read.inner {
            Inner::Leader(conn) => conn.changes(),
            Inner::Tx(tx) => tx.changes(),
            Inner::Reader(_) => unreachable!("DbWrite never wraps a follower reader"),
        }
    }
}

impl Database {
    /// 是否是 follower 打开的库（daemon）。仓储里只有需要两条不同 SQL 路径时才看它。
    pub fn is_follower(&self) -> bool {
        self.follower.is_some()
    }

    /// 读。主库：拿连接锁后执行 `read`；follower：[`Database::follower_read`]。
    pub fn read<T, E: FromDbAccess>(
        &self,
        read: impl FnOnce(&DbRead<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        if !self.is_follower() {
            let conn = self.connection().map_err(E::from_db_access)?;
            return read(&DbRead::new(Inner::Leader(&conn)));
        }
        let mut out = None;
        self.follower_read(|reader| {
            out = Some(read(&DbRead::new(Inner::Reader(reader))));
            Ok(())
        })
        .map_err(|e| E::from_db_access(e.into()))?;
        out.expect("follower_read ran the callback")
    }

    /// 在一个读事务里读（回调里的多条查询看同一个快照）。主库：`Deferred` 事务，回调 `Ok`
    /// 后提交、`Err` 回滚；follower：[`Database::follower_read_snapshot`]，句柄另带连接世代。
    pub fn read_snapshot<T, E: FromDbAccess>(
        &self,
        read: impl FnOnce(&DbRead<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        if !self.is_follower() {
            let mut conn = self.connection().map_err(E::from_db_access)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .map_err(|e| E::from_db_access(e.into()))?;
            let out = read(&DbRead::new(Inner::Leader(&tx)))?;
            tx.commit().map_err(|e| E::from_db_access(e.into()))?;
            return Ok(out);
        }
        let mut out = None;
        self.follower_read_snapshot_with_generation(|reader, generation| {
            out = Some(read(&DbRead {
                inner: Inner::Reader(reader),
                generation: Some(generation),
            }));
            Ok(())
        })
        .map_err(|e| E::from_db_access(e.into()))?;
        out.expect("follower_read_snapshot ran the callback")
    }

    /// 写，主库上不开事务（逐条自动提交，与原来的仓储代码相同）；follower 上整段一个写事务。
    pub fn write<T, E: FromDbAccess>(
        &self,
        write: impl FnOnce(&DbWrite<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        if !self.is_follower() {
            let conn = self.connection().map_err(E::from_db_access)?;
            return write(&DbWrite::new(Inner::Leader(&conn)));
        }
        self.follower_write(|w| write(w).map(TxOutcome::Commit))
    }

    /// 写事务：主库上开 `behavior` 的事务（`Ok` 提交、`Err` 回滚，与原来的
    /// `transaction()` / `unchecked_transaction()` / `transaction_with_behavior` 相同）；
    /// follower 上同 [`Database::write`]（`BEGIN IMMEDIATE`、事务内重查窗口）。
    pub fn write_tx<T, E: FromDbAccess>(
        &self,
        behavior: TransactionBehavior,
        write: impl FnOnce(&DbWrite<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        self.write_tx_outcome(behavior, |w| write(w).map(TxOutcome::Commit))
    }

    /// 同 [`Database::write_tx`]，回调返回 [`TxOutcome::Rollback`] 时两边都回滚、照样交回值：
    /// 原来「提前 `return Ok` 而不提交、事务随 drop 回滚」的路径（Codex S8b-R 第一轮第 2 条）。
    pub fn write_tx_outcome<T, E: FromDbAccess>(
        &self,
        behavior: TransactionBehavior,
        write: impl FnOnce(&DbWrite<'_>) -> Result<TxOutcome<T>, E>,
    ) -> Result<T, E> {
        if !self.is_follower() {
            let mut conn = self.connection().map_err(E::from_db_access)?;
            let tx = conn
                .transaction_with_behavior(behavior)
                .map_err(|e| E::from_db_access(e.into()))?;
            return match write(&DbWrite::new(Inner::Leader(&tx)))? {
                TxOutcome::Commit(out) => {
                    tx.commit().map_err(|e| E::from_db_access(e.into()))?;
                    Ok(out)
                }
                // `Transaction` 的 drop 回滚，与原来提前返回时相同。
                TxOutcome::Rollback(out) => Ok(out),
            };
        }
        self.follower_write(write)
    }

    /// follower 的写：一个 `follower_write_tx`。回调的值先存在外面，`follower_write_tx` 只看
    /// 提交 / 回滚：
    /// - `Commit`：提交；提交了但恢复 `query_only` 失败（`CommittedButCleanupFailed`）时**照样交回值**
    ///   ——写入已经落盘，调用方的提交后动作（`TaskBindingService` 的通知）必须照常执行一次。
    ///   失败信号留在 follower 状态里（`follower_write_tx` 已标 `VerificationFailed`，之后的写入被拒，
    ///   要 `refresh_follower`），这里另记一条告警（Codex S8b-R 第一轮第 4 条）；
    /// - `Rollback` / 回调 `Err`：交给 `follower_write_tx` 一个占位错误让它回滚，调用方拿到值 / 原错误。
    fn follower_write<T, E: FromDbAccess>(
        &self,
        write: impl FnOnce(&DbWrite<'_>) -> Result<TxOutcome<T>, E>,
    ) -> Result<T, E> {
        let mut stash: Option<Result<TxOutcome<T>, E>> = None;
        let result = self.follower_write_tx(|tx| {
            let outcome = write(&DbWrite::new(Inner::Tx(tx)));
            let verdict = match &outcome {
                Ok(TxOutcome::Commit(_)) => Ok(()),
                Ok(TxOutcome::Rollback(_)) => Err(AppError::coded(
                    ROLLBACK_REQUESTED,
                    "repository write asked for a rollback",
                )),
                Err(_) => Err(AppError::coded(
                    CALLBACK_FAILED,
                    "repository write callback failed",
                )),
            };
            stash = Some(outcome);
            verdict
        });
        match (result, stash) {
            (Ok(()), Some(Ok(TxOutcome::Commit(value)))) => Ok(value),
            (
                Err(super::FollowerWriteError::CommittedButCleanupFailed(message)),
                Some(Ok(TxOutcome::Commit(value))),
            ) => {
                warn!(
                    err = %message,
                    "Follower write committed but query_only could not be restored; \
                     the follower stays not writable until refreshed"
                );
                Ok(value)
            }
            (Err(super::FollowerWriteError::Writer(_)), Some(Ok(TxOutcome::Rollback(value)))) => {
                Ok(value)
            }
            (Err(super::FollowerWriteError::Writer(_)), Some(Err(error))) => Err(error),
            (Err(other), _) => Err(E::from_db_access(other.into())),
            (Ok(()), _) => unreachable!("follower_write_tx committed without a Commit outcome"),
        }
    }
}

/// [`DbRead::prepare`] / [`DbRead::with_statement`] 拿到了写语句（主库上同样拒绝，免得只在
/// follower 上才暴露）。
const WRITE_THROUGH_PREPARE: &str = "DB_ACCESS_WRITE_THROUGH_PREPARE";

/// follower 写回调返回 `Err` 时交给 `follower_write_tx` 的占位错误（让它回滚）；
/// 调用方拿到的是回调自己的错误。
const CALLBACK_FAILED: &str = "DB_ACCESS_CALLBACK_FAILED";

/// follower 写回调返回 [`TxOutcome::Rollback`] 时交给 `follower_write_tx` 的占位错误。
const ROLLBACK_REQUESTED: &str = "DB_ACCESS_ROLLBACK_REQUESTED";
