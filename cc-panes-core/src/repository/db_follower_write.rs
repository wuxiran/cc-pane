//! follower 的唯一写入口：[`Database::follower_write_tx`]。
//!
//! 窗口检查必须和写入在**同一个**写事务里：`BEGIN IMMEDIATE` 拿到写锁之后，桌面的迁移
//! （它也要写锁）不可能插进来，此时重读的版本就是这次写入面对的版本。连接级 TEMP 触发器做不到
//! 这一点：它们只覆盖打开时已有的表（Codex S2 第二轮第 3 条），所以已经去掉。

use super::{read_schema_version, FollowerAccess, FollowerState, ReadOnlyReason, SchemaPosition};
use crate::repository::Database;
use crate::utils::error::AppError;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::collections::HashMap;
use std::fmt;
use std::ops::RangeInclusive;
use tracing::warn;

/// [`Database::follower_write_tx`] 的失败原因。除 `Writer` 外，写入闭包都**没有**执行。
#[derive(Debug)]
pub enum FollowerWriteError {
    /// 不是 follower 打开的库（迁移模式的 `Database` 不走这条路）。
    NotFollower,
    /// 当前句柄只读（窗口外、文件不可写或上次重查失败）；先 `refresh_follower`。
    NotWritable { access: FollowerAccess },
    /// 写事务里重读到的版本不在窗口内：事务已回滚，follower 已降为只读状态。
    OutOfWindow {
        found: i64,
        window: RangeInclusive<i64>,
    },
    /// 开事务、重读版本、提交或恢复 `query_only` 失败。
    Sqlite(String),
    /// 写入闭包自己返回的错误（事务已回滚）。
    Writer(AppError),
}

impl FollowerWriteError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFollower => "DB_FOLLOWER_NOT_FOLLOWER",
            Self::NotWritable { .. } => "DB_FOLLOWER_READ_ONLY",
            Self::OutOfWindow { .. } => "DB_SCHEMA_OUT_OF_WINDOW",
            Self::Sqlite(_) => "DB_FOLLOWER_WRITE_FAILED",
            Self::Writer(_) => "DB_FOLLOWER_WRITE_FAILED",
        }
    }
}

impl fmt::Display for FollowerWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFollower => write!(f, "database was not opened as a follower"),
            Self::NotWritable { access } => write!(f, "follower is not writable ({access:?})"),
            Self::OutOfWindow { found, window } => write!(
                f,
                "schema version {found} is outside the follower window {}..={}; write rolled back",
                window.start(),
                window.end()
            ),
            Self::Sqlite(message) => write!(f, "follower write failed: {message}"),
            Self::Writer(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for FollowerWriteError {}

impl From<FollowerWriteError> for AppError {
    fn from(error: FollowerWriteError) -> Self {
        let code = error.code();
        match error {
            FollowerWriteError::Writer(inner) => inner,
            FollowerWriteError::OutOfWindow { found, ref window } => AppError::coded_with_params(
                code,
                error.to_string(),
                HashMap::from([
                    ("found".into(), found.to_string()),
                    ("min".into(), window.start().to_string()),
                    ("max".into(), window.end().to_string()),
                ]),
            ),
            other => AppError::coded_with_params(code, other.to_string(), HashMap::new()),
        }
    }
}

impl Database {
    /// follower 的写事务。**follower 的每个写者（S8 的 daemon）都必须用它写库。**
    ///
    /// 1. 状态不是读写（窗口外、句柄只读、重查失败）→ `NotWritable`，不碰库；
    /// 2. 临时关掉 `query_only`，`BEGIN IMMEDIATE`（拿写锁，桌面迁移进不来）；
    /// 3. 事务内重读 `MAX(schema_migrations.version)`：不在窗口内 → 回滚、状态降为只读、
    ///    返回 `OutOfWindow`；
    /// 4. 执行 `write`；`Ok` 提交，`Err` 回滚；
    /// 5. 无论结果如何恢复 `query_only = ON`，恢复失败则状态记为 `VerificationFailed`。
    pub fn follower_write_tx<T>(
        &self,
        write: impl FnOnce(&Transaction<'_>) -> Result<T, AppError>,
    ) -> Result<T, FollowerWriteError> {
        let state = self
            .follower
            .as_ref()
            .ok_or(FollowerWriteError::NotFollower)?;
        let mut connection = self
            .conn
            .lock()
            .map_err(|e| FollowerWriteError::Sqlite(format!("connection lock poisoned: {e}")))?;
        let current = state
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .access;
        // 只看缓存状态：它在打开 / refresh 时按句柄的实际权限（is_readonly）定下来，
        // 窗口检查失败或 refresh 失败时立即降级。真正的窗口检查在下面的写事务里。
        if current != FollowerAccess::ReadWrite {
            return Err(FollowerWriteError::NotWritable { access: current });
        }

        set_query_only(&connection, false)?;
        let result = run_checked(state, &mut connection, write);
        if let Err(error) = set_query_only(&connection, true) {
            warn!(err = %error, "Could not restore query_only on the follower connection");
            mark_read_only(state, None, ReadOnlyReason::VerificationFailed);
            return Err(error);
        }
        result
    }
}

fn run_checked<T>(
    state: &FollowerState,
    connection: &mut Connection,
    write: impl FnOnce(&Transaction<'_>) -> Result<T, AppError>,
) -> Result<T, FollowerWriteError> {
    let sqlite = |e: rusqlite::Error| FollowerWriteError::Sqlite(e.to_string());
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite)?;
    let found = read_schema_version(&tx).map_err(|e| FollowerWriteError::Sqlite(e.to_string()))?;
    match SchemaPosition::classify(found, &state.window) {
        SchemaPosition::InWindow => {}
        position => {
            drop(tx);
            let reason = if position == SchemaPosition::Older {
                ReadOnlyReason::SchemaOlder
            } else {
                ReadOnlyReason::SchemaNewer
            };
            warn!(
                found,
                "Follower write refused: schema left the window inside the write transaction"
            );
            mark_read_only(state, Some(found), reason);
            return Err(FollowerWriteError::OutOfWindow {
                found,
                window: state.window.clone(),
            });
        }
    }
    let value = write(&tx).map_err(FollowerWriteError::Writer)?;
    tx.commit().map_err(sqlite)?;
    Ok(value)
}

fn set_query_only(connection: &Connection, on: bool) -> Result<(), FollowerWriteError> {
    connection
        .pragma_update(None, "query_only", if on { "ON" } else { "OFF" })
        .map_err(|e| FollowerWriteError::Sqlite(format!("query_only: {e}")))
}

/// 缓存状态降为只读（句柄由下一次 `refresh_follower` 换成只读连接；在那之前
/// `follower_write_tx` 看到非 `ReadWrite` 状态就直接拒绝）。
fn mark_read_only(state: &FollowerState, found: Option<i64>, reason: ReadOnlyReason) {
    let mut status = state.status.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(found) = found {
        status.schema_version = found;
    }
    status.access = FollowerAccess::ReadOnly(reason);
}
