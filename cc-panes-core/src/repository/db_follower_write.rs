//! follower 的读写入口：[`Database::follower_write_tx`]（唯一的写入口）和
//! [`Database::follower_read`]。follower 的 `Database::connection()` 一律报错。
//!
//! 窗口检查必须和写入在**同一个**写事务里：`BEGIN IMMEDIATE` 拿到写锁之后，桌面的迁移
//! （它也要写锁）不可能插进来，此时重读的版本就是这次写入面对的版本。
//!
//! 清理由 [`WriteScope`] 的 `Drop` 负责，回调 panic 时同样执行：回滚未结束的事务、
//! 恢复 `query_only`，并把 follower 标为 `VerificationFailed`。

use super::handle::{FollowerReader, FollowerTx, ReentryGuard};
use super::{read_schema_version, FollowerAccess, FollowerState, ReadOnlyReason, SchemaPosition};
use crate::repository::Database;
use crate::utils::error::AppError;
use rusqlite::Connection;
use std::collections::HashMap;
use std::fmt;
use std::ops::RangeInclusive;
use std::sync::MutexGuard;
use tracing::warn;

/// [`Database::follower_write_tx`] 的失败原因。
///
/// | 变体 | 回调执行了吗 | 提交了吗 |
/// |---|---|---|
/// | `NotFollower`、`Reentrant`、`Poisoned`、`NotWritable`、`OutOfWindow`、`Begin` | 否 | 否 |
/// | `Writer`、`TransactionEnded`、`CommitFailed` | 是 | 否（已回滚） |
/// | `CommittedButCleanupFailed` | 是 | **是** |
#[derive(Debug)]
pub enum FollowerWriteError {
    /// 不是 follower 打开的库（迁移模式的 `Database` 不走这条路）。
    NotFollower,
    /// 同一线程在这个 follower 的回调里又调了 follower 入口（会在连接锁上自锁死）。
    Reentrant,
    /// 之前有回调 panic，连接锁已中毒；follower 已标为 `VerificationFailed`，需要重新打开。
    Poisoned,
    /// 当前不可写（窗口外、句柄只读、上次重查或清理失败）；先 `refresh_follower`。
    NotWritable { access: FollowerAccess },
    /// 写事务里重读到的版本不在窗口内：事务已回滚，follower 已降为只读状态。
    OutOfWindow {
        found: i64,
        window: RangeInclusive<i64>,
    },
    /// 开事务前后的准备步骤失败（关 `query_only`、`BEGIN IMMEDIATE`、重读版本）。
    Begin(String),
    /// 回调返回的错误；事务已回滚。
    Writer(AppError),
    /// 回调执行期间外层事务被提前结束（例如触发器 `RAISE(ROLLBACK)`）；之后的语句被拒，
    /// 结束前的写入随那次回滚撤销。follower 已标为 `VerificationFailed`。
    TransactionEnded,
    /// `COMMIT` 失败；已尝试回滚。
    CommitFailed(String),
    /// 已提交，但恢复 `query_only` 失败；follower 已标为 `VerificationFailed`。
    CommittedButCleanupFailed(String),
}

impl FollowerWriteError {
    /// 错误码。`Writer` 取回调错误自己的码（没有码时为 `DB_FOLLOWER_WRITE_FAILED`），
    /// 与转换成 [`AppError`] 后的码一致。
    pub fn code(&self) -> &str {
        match self {
            Self::Writer(inner) => inner.code().unwrap_or(WRITE_FAILED),
            Self::NotFollower => "DB_FOLLOWER_NOT_FOLLOWER",
            Self::Reentrant => "DB_FOLLOWER_REENTRANT",
            Self::Poisoned => "DB_FOLLOWER_POISONED",
            Self::NotWritable { .. } => "DB_FOLLOWER_READ_ONLY",
            Self::OutOfWindow { .. } => "DB_SCHEMA_OUT_OF_WINDOW",
            Self::Begin(_) | Self::CommitFailed(_) => WRITE_FAILED,
            Self::TransactionEnded => super::handle::TX_ENDED,
            Self::CommittedButCleanupFailed(_) => "DB_FOLLOWER_CLEANUP_FAILED",
        }
    }

    /// 写入是否已经提交（只有 `CommittedButCleanupFailed`）。
    pub fn committed(&self) -> bool {
        matches!(self, Self::CommittedButCleanupFailed(_))
    }
}

impl fmt::Display for FollowerWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFollower => write!(f, "database was not opened as a follower"),
            Self::Reentrant => write!(
                f,
                "follower entry point called from inside a follower callback"
            ),
            Self::Poisoned => write!(
                f,
                "follower connection is poisoned by an earlier panic; reopen it"
            ),
            Self::NotWritable { access } => write!(f, "follower is not writable ({access:?})"),
            Self::OutOfWindow { found, window } => write!(
                f,
                "schema version {found} is outside the follower window {}..={}; write rolled back",
                window.start(),
                window.end()
            ),
            Self::Begin(message) => write!(f, "follower write could not start: {message}"),
            Self::Writer(error) => write!(f, "{error}"),
            Self::TransactionEnded => {
                write!(f, "follower write transaction ended early; rolled back")
            }
            Self::CommitFailed(message) => write!(f, "follower commit failed: {message}"),
            Self::CommittedButCleanupFailed(message) => write!(
                f,
                "follower write committed, but restoring query_only failed: {message}"
            ),
        }
    }
}

impl std::error::Error for FollowerWriteError {}

impl From<FollowerWriteError> for AppError {
    fn from(error: FollowerWriteError) -> Self {
        let code = error.code().to_string();
        let code = code.as_str();
        match error {
            FollowerWriteError::Writer(inner) if inner.code().is_some() => inner,
            FollowerWriteError::Writer(inner) => {
                AppError::coded_with_params(code, inner.to_string(), HashMap::new())
            }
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

const WRITE_FAILED: &str = "DB_FOLLOWER_WRITE_FAILED";

impl Database {
    /// follower 的写事务。**follower 的每个写者（S8 的 daemon）都必须用它写库。**
    ///
    /// 1. 重入、锁中毒、状态不是读写 → 对应错误，不碰库；
    /// 2. 临时关 `query_only`，`BEGIN IMMEDIATE`（拿写锁，桌面迁移进不来）；
    /// 3. 事务内重读版本：不在窗口内 → 回滚、降为只读、`OutOfWindow`，回调不执行；
    /// 4. 回调拿到受限句柄 [`FollowerTx`]；之后若事务已被提前结束 → `TransactionEnded`；
    ///    回调 `Err` → 回滚、`Writer`；`Ok` → `COMMIT`；
    /// 5. 恢复 `query_only = ON`（panic 时由 `Drop` 完成）。
    pub fn follower_write_tx<T>(
        &self,
        write: impl FnOnce(&FollowerTx<'_>) -> Result<T, AppError>,
    ) -> Result<T, FollowerWriteError> {
        let state = self
            .follower
            .as_ref()
            .ok_or(FollowerWriteError::NotFollower)?;
        let _reentry = ReentryGuard::enter(self).ok_or(FollowerWriteError::Reentrant)?;
        let connection = lock_follower(self, state)?;
        let current = state
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .access;
        if current != FollowerAccess::ReadWrite {
            return Err(FollowerWriteError::NotWritable { access: current });
        }

        set_query_only(&connection, false).map_err(FollowerWriteError::Begin)?;
        let scope = WriteScope::new(&connection, state);
        connection
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| FollowerWriteError::Begin(e.to_string()))?;
        check_window(&connection, state)?;

        let handle = FollowerTx::new(&connection);
        let outcome = write(&handle);
        if handle.ended() {
            mark_read_only(state, None, ReadOnlyReason::VerificationFailed);
            return Err(FollowerWriteError::TransactionEnded);
        }
        let value = outcome.map_err(FollowerWriteError::Writer)?;
        connection
            .execute_batch("COMMIT")
            .map_err(|e| FollowerWriteError::CommitFailed(e.to_string()))?;
        scope
            .finish()
            .map_err(FollowerWriteError::CommittedButCleanupFailed)?;
        Ok(value)
    }

    /// follower 的只读访问：回调拿到 [`FollowerReader`]，只能跑单条只读查询。
    pub fn follower_read<T>(
        &self,
        read: impl FnOnce(&FollowerReader<'_>) -> Result<T, AppError>,
    ) -> Result<T, FollowerWriteError> {
        let state = self
            .follower
            .as_ref()
            .ok_or(FollowerWriteError::NotFollower)?;
        let _reentry = ReentryGuard::enter(self).ok_or(FollowerWriteError::Reentrant)?;
        let connection = lock_follower(self, state)?;
        read(&FollowerReader::new(&connection)).map_err(FollowerWriteError::Writer)
    }

    /// 同 [`Database::follower_read`]，但整个回调在一个读事务（`BEGIN DEFERRED`）里：
    /// 回调里的多条查询看到同一个快照（S8b-R，`task_bindings` 分页查询要的一致性）。
    /// 读句柄的闸门拒绝事务控制语句，回调结束不了这个事务；回调返回后提交（只读事务，
    /// 提交只是放掉读锁）。回调出错或 panic 时由 [`ReadScope`] 回滚。
    pub fn follower_read_snapshot<T>(
        &self,
        read: impl FnOnce(&FollowerReader<'_>) -> Result<T, AppError>,
    ) -> Result<T, FollowerWriteError> {
        self.follower_read_snapshot_with_generation(|reader, _| read(reader))
    }

    /// 同 [`Database::follower_read_snapshot`]，回调另外拿到连接世代（在同一把连接锁里读出）。
    pub(crate) fn follower_read_snapshot_with_generation<T>(
        &self,
        read: impl FnOnce(&FollowerReader<'_>, u64) -> Result<T, AppError>,
    ) -> Result<T, FollowerWriteError> {
        let state = self
            .follower
            .as_ref()
            .ok_or(FollowerWriteError::NotFollower)?;
        let _reentry = ReentryGuard::enter(self).ok_or(FollowerWriteError::Reentrant)?;
        let connection = lock_follower(self, state)?;
        connection
            .execute_batch("BEGIN DEFERRED")
            .map_err(|e| FollowerWriteError::Begin(e.to_string()))?;
        let scope = ReadScope(&connection);
        let generation = state.generation();
        let value = read(&FollowerReader::new(&connection), generation)
            .map_err(FollowerWriteError::Writer)?;
        drop(scope);
        Ok(value)
    }
}

/// 读事务的收尾：离开作用域（含错误返回、panic 展开）时结束仍在进行的读事务。
/// 读事务没有写入，`ROLLBACK` 与 `COMMIT` 效果相同；失败时只记日志。
struct ReadScope<'a>(&'a Connection);

impl Drop for ReadScope<'_> {
    fn drop(&mut self) {
        if !self.0.is_autocommit() {
            if let Err(error) = self.0.execute_batch("ROLLBACK") {
                warn!(err = %error, "Could not end the follower read snapshot");
            }
        }
    }
}

/// 拿连接锁；锁已中毒（之前有回调 panic）时标 `VerificationFailed` 并返回 `Poisoned`。
pub(super) fn lock_follower<'d>(
    db: &'d Database,
    state: &FollowerState,
) -> Result<MutexGuard<'d, Connection>, FollowerWriteError> {
    db.conn.lock().map_err(|_| {
        warn!("Follower connection lock is poisoned; treating the follower as not writable");
        mark_read_only(state, None, ReadOnlyReason::VerificationFailed);
        FollowerWriteError::Poisoned
    })
}

fn check_window(connection: &Connection, state: &FollowerState) -> Result<(), FollowerWriteError> {
    let found =
        read_schema_version(connection).map_err(|e| FollowerWriteError::Begin(e.to_string()))?;
    let reason = match SchemaPosition::classify(found, &state.window) {
        SchemaPosition::InWindow => return Ok(()),
        SchemaPosition::Older => ReadOnlyReason::SchemaOlder,
        SchemaPosition::Newer => ReadOnlyReason::SchemaNewer,
    };
    warn!(
        found,
        "Follower write refused: schema left the window inside the write transaction"
    );
    mark_read_only(state, Some(found), reason);
    Err(FollowerWriteError::OutOfWindow {
        found,
        window: state.window.clone(),
    })
}

/// 写事务的清理：正常路径调 [`WriteScope::finish`]；其余路径（错误返回、panic 展开）由
/// `Drop` 回滚未结束的事务并恢复 `query_only`。panic 或恢复失败时标 `VerificationFailed`。
struct WriteScope<'a> {
    connection: &'a Connection,
    state: &'a FollowerState,
    finished: bool,
}

impl<'a> WriteScope<'a> {
    fn new(connection: &'a Connection, state: &'a FollowerState) -> Self {
        Self {
            connection,
            state,
            finished: false,
        }
    }

    /// 已提交之后恢复 `query_only`。
    fn finish(mut self) -> Result<(), String> {
        self.finished = true;
        restore_query_only(self.connection).inspect_err(|error| {
            warn!(err = %error, "Could not restore query_only on the follower connection");
            mark_read_only(self.state, None, ReadOnlyReason::VerificationFailed);
        })
    }
}

impl Drop for WriteScope<'_> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        // 回滚失败，或回滚后事务仍在（`!is_autocommit`），都按不可写处理（Codex 第四轮）。
        let rolled_back = self.connection.is_autocommit()
            || (rollback(self.connection).is_ok() && self.connection.is_autocommit());
        let restored = restore_query_only(self.connection).is_ok();
        if std::thread::panicking() || !restored || !rolled_back {
            warn!(
                panicking = std::thread::panicking(),
                restored, rolled_back, "Follower write aborted abnormally; marking it not writable"
            );
            mark_read_only(self.state, None, ReadOnlyReason::VerificationFailed);
        }
    }
}

/// 回滚未结束的事务。测试可以用 [`fail_rollback_once`] 让它报错或假装成功。
fn rollback(connection: &Connection) -> Result<(), String> {
    #[cfg(test)]
    match FAIL_ROLLBACK.with(|mode| mode.replace(None)) {
        Some(RollbackFailure::ErrorAfterRollingBack) => {
            let _ = connection.execute_batch("ROLLBACK");
            return Err("injected rollback error".to_string());
        }
        Some(RollbackFailure::OkButStillActive) => return Ok(()),
        None => {}
    }
    connection
        .execute_batch("ROLLBACK")
        .map_err(|e| format!("rollback: {e}"))
}

/// 测试注入的回滚失败方式。
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(super) enum RollbackFailure {
    /// 真的回滚了，但报错。
    ErrorAfterRollingBack,
    /// 报成功，但事务还在。
    OkButStillActive,
}

#[cfg(test)]
thread_local! {
    static FAIL_ROLLBACK: std::cell::Cell<Option<RollbackFailure>> = const { std::cell::Cell::new(None) };
}

/// 测试用：在 `f` 里让下一次回滚按 `mode` 失败。
#[cfg(test)]
pub(super) fn fail_rollback_once<T>(mode: RollbackFailure, f: impl FnOnce() -> T) -> T {
    FAIL_ROLLBACK.with(|flag| flag.set(Some(mode)));
    let result = f();
    FAIL_ROLLBACK.with(|flag| flag.set(None));
    result
}

/// 恢复 `query_only = ON`。测试可以用 [`fail_restore_once`] 让下一次恢复失败。
fn restore_query_only(connection: &Connection) -> Result<(), String> {
    #[cfg(test)]
    if FAIL_RESTORE.with(|flag| flag.replace(false)) {
        return Err("injected query_only restore failure".to_string());
    }
    set_query_only(connection, true)
}

#[cfg(test)]
thread_local! {
    static FAIL_RESTORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 测试用：在 `f` 里让下一次恢复 `query_only` 失败。
#[cfg(test)]
pub(crate) fn fail_restore_once<T>(f: impl FnOnce() -> T) -> T {
    FAIL_RESTORE.with(|flag| flag.set(true));
    let result = f();
    FAIL_RESTORE.with(|flag| flag.set(false));
    result
}

fn set_query_only(connection: &Connection, on: bool) -> Result<(), String> {
    connection
        .pragma_update(None, "query_only", if on { "ON" } else { "OFF" })
        .map_err(|e| format!("query_only: {e}"))
}

/// 缓存状态降为只读（句柄由下一次 `refresh_follower` 换成只读连接；在那之前
/// `follower_write_tx` 看到非 `ReadWrite` 状态就直接拒绝）。
pub(super) fn mark_read_only(state: &FollowerState, found: Option<i64>, reason: ReadOnlyReason) {
    let mut status = state.status.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(found) = found {
        status.schema_version = found;
    }
    status.access = FollowerAccess::ReadOnly(reason);
}
