//! 仓储访问层（docs/123 §8.4a，S8b-R）：同一段仓储代码挂在主库（桌面）和 follower（daemon）上。
//!
//! - [`Database::read`]：主库 = 直接拿连接锁（与原来的 `connection()` 相同）；follower =
//!   [`Database::follower_read`]，回调拿到受闸门约束的只读句柄。
//! - [`Database::write`]：主库 = 连接锁 + 自动提交，**与原来逐条 `execute` 完全相同**（不额外开事务）；
//!   follower = [`Database::follower_write_tx`]，整个回调是一个 `BEGIN IMMEDIATE` 事务，事务内重查窗口。
//! - [`Database::write_tx`]：原来自己开事务的仓储方法用它。主库 = 同样行为（`behavior`）的
//!   `Transaction`，回调 `Ok` 提交、`Err` 回滚；follower 同 `write`。
//!
//! 句柄 [`DbRead`] / [`DbWrite`] 只暴露单条语句的操作，返回 `rusqlite::Result`，仓储里匹配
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

impl DbRead<'_> {
    /// 预备一条**只读**语句（`SELECT` 等，`sqlite3_stmt_readonly`）交给调用方持有，
    /// 用法同 `Connection::prepare`。写语句用 [`DbWrite::execute`]：follower 要在每条写语句
    /// 之后检查事务是否已被提前结束，持有的语句做不到。
    ///
    /// follower 上持有期间句柄的忙标志一直置位：同一回调里在它释放前再跑别的语句返回
    /// `DB_FOLLOWER_REENTRANT`，先让语句离开作用域。主库上只多一道只读检查，SQL 不变。
    pub fn prepare(&self, sql: &str) -> rusqlite::Result<DbStatement<'_>> {
        match self.inner {
            Inner::Leader(conn) => {
                let stmt = conn.prepare(sql)?;
                if !stmt.readonly() {
                    return Err(super::follower::gate_error(AppError::coded(
                        WRITE_THROUGH_PREPARE,
                        format!("DbRead::prepare only takes read-only statements: {sql}"),
                    )));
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

    /// 预备一条语句交给 `op`（主库 = `Connection::prepare`；follower = 闸门 + 只读 / 写事务检查）。
    /// `op` 只拿到这一条语句，拿不到连接。
    pub fn with_statement<T>(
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

    /// 同 `Connection::query_row`。
    pub fn query_row<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        match self.inner {
            Inner::Leader(conn) => conn.query_row(sql, params, map),
            _ => self.with_statement(sql, |stmt| stmt.query_row(params, map)),
        }
    }

    /// `prepare` + `query_map` + 收集；任一行出错即返回该错误。
    pub fn query_rows<T, P: Params>(
        &self,
        sql: &str,
        params: P,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        self.with_statement(sql, |stmt| {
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
            _ => self.with_statement(sql, |stmt| stmt.execute(params)),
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
            return read(&DbRead {
                inner: Inner::Leader(&conn),
            });
        }
        let mut out = None;
        self.follower_read(|reader| {
            out = Some(read(&DbRead {
                inner: Inner::Reader(reader),
            }));
            Ok(())
        })
        .map_err(|e| E::from_db_access(e.into()))?;
        out.expect("follower_read ran the callback")
    }

    /// 在一个读事务里读（回调里的多条查询看同一个快照）。主库：`Deferred` 事务，回调 `Ok`
    /// 后提交、`Err` 回滚；follower：[`Database::follower_read_snapshot`]。
    pub fn read_snapshot<T, E: FromDbAccess>(
        &self,
        read: impl FnOnce(&DbRead<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        if !self.is_follower() {
            let mut conn = self.connection().map_err(E::from_db_access)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .map_err(|e| E::from_db_access(e.into()))?;
            let out = read(&DbRead {
                inner: Inner::Leader(&tx),
            })?;
            tx.commit().map_err(|e| E::from_db_access(e.into()))?;
            return Ok(out);
        }
        let mut out = None;
        self.follower_read_snapshot(|reader| {
            out = Some(read(&DbRead {
                inner: Inner::Reader(reader),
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
            return write(&DbWrite {
                read: DbRead {
                    inner: Inner::Leader(&conn),
                },
            });
        }
        self.follower_write(write)
    }

    /// 写事务：主库上开 `behavior` 的事务（`Ok` 提交、`Err` 回滚，与原来的
    /// `transaction()` / `unchecked_transaction()` / `transaction_with_behavior` 相同）；
    /// follower 上同 [`Database::write`]（`BEGIN IMMEDIATE`、事务内重查窗口）。
    pub fn write_tx<T, E: FromDbAccess>(
        &self,
        behavior: TransactionBehavior,
        write: impl FnOnce(&DbWrite<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        if !self.is_follower() {
            let mut conn = self.connection().map_err(E::from_db_access)?;
            let tx = conn
                .transaction_with_behavior(behavior)
                .map_err(|e| E::from_db_access(e.into()))?;
            let out = write(&DbWrite {
                read: DbRead {
                    inner: Inner::Leader(&tx),
                },
            })?;
            tx.commit().map_err(|e| E::from_db_access(e.into()))?;
            return Ok(out);
        }
        self.follower_write(write)
    }

    fn follower_write<T, E: FromDbAccess>(
        &self,
        write: impl FnOnce(&DbWrite<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut failed = None;
        let result = self.follower_write_tx(|tx| {
            write(&DbWrite {
                read: DbRead {
                    inner: Inner::Tx(tx),
                },
            })
            .map_err(|error| {
                failed = Some(error);
                AppError::coded(CALLBACK_FAILED, "repository write callback failed")
            })
        });
        match result {
            Ok(value) => Ok(value),
            Err(super::FollowerWriteError::Writer(_)) if failed.is_some() => {
                Err(failed.take().expect("checked above"))
            }
            Err(other) => Err(E::from_db_access(other.into())),
        }
    }
}

/// [`DbRead::prepare`] 拿到了写语句（主库上同样拒绝，免得只在 follower 上才暴露）。
const WRITE_THROUGH_PREPARE: &str = "DB_ACCESS_WRITE_THROUGH_PREPARE";

/// follower 写回调返回 `Err` 时交给 `follower_write_tx` 的占位错误（让它回滚）；
/// 调用方拿到的是回调自己的错误。
const CALLBACK_FAILED: &str = "DB_ACCESS_CALLBACK_FAILED";
