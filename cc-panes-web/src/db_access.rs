//! data.db 写入门控（docs/123「S2b 记录」）。
//!
//! 随附模式下 web 的仓储用一条普通连接（`Database::open_companion`），写入靠两层门控：
//! - **连接层**：只读期间连接保持 `query_only = ON`，漏网的写入在 SQLite 层被拒、不会提交；
//! - **路由层**：[`crate::route_policy`] 把会写 data.db 的路由（`DbWrite`）在 handler 之前拒掉
//!   （`503 DB_READ_ONLY`），避免「文件已删、库记录还在」这类半截操作。
//!
//! 两层之间的竞态（Codex S2 第二轮 #4：预检通过、handler 跑到一半库变只读）用一把
//! `tokio::sync::RwLock` 消掉：每个 `DbWrite` 请求在整个 handler 期间持有读锁（[`WritePermit`]）；
//! 权限切换（改 `query_only`、改缓存状态）要拿写锁，也就是**等在途的写请求全部结束**。
//! 所以一个已放行的写请求从头到尾看到的都是可写的连接。
//!
//! 状态来源：每 [`REFRESH_INTERVAL`] 重读一次 `MAX(schema_migrations.version)`；缓存为只读时，
//! 写请求会先当场重查一次，桌面刚迁移完就不用等下一个周期。
//!
//! migrate 模式（独立部署、回退开关）是 [`DbAccess::unrestricted`]：不加锁、不门控，行为与 S2b 之前相同。

use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cc_panes_core::repository::{
    Database, FollowerAccess, FollowerStatus, ReadOnlyReason, SchemaPosition,
};
use cc_panes_core::utils::error::AppError;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};
use tracing::{info, warn};

/// 后台重查 schema 的间隔。
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(5);

/// 一个已放行的 `DbWrite` 请求持有的许可；`None` 表示不受限（migrate 模式）。
pub type WritePermit = Option<OwnedRwLockReadGuard<()>>;

/// web 进程对 data.db 的写入权限。克隆共享同一份状态。
#[derive(Clone, Default)]
pub struct DbAccess {
    inner: Option<Arc<Inner>>,
}

struct Inner {
    database: Arc<Database>,
    window: RangeInclusive<i64>,
    status: Mutex<FollowerStatus>,
    /// 读锁 = 在途的 `DbWrite` 请求；写锁 = 权限切换。
    transition: Arc<RwLock<()>>,
    /// 串行化 refresh，避免两次重查交错写缓存。
    refreshing: tokio::sync::Mutex<()>,
}

/// 给用户看的处理办法。
pub fn read_only_hint(reason: ReadOnlyReason) -> &'static str {
    match reason {
        ReadOnlyReason::SchemaOlder => {
            "data.db is older than this cc-panes-web: start the CC-Panes desktop app to finish \
             upgrading the database; writes resume automatically afterwards \
             (数据库版本旧于本 web 服务：先启动桌面完成升级)"
        }
        ReadOnlyReason::SchemaNewer => {
            "data.db was upgraded by a newer CC-Panes desktop app: update CC-Panes so the web \
             server matches the desktop (数据库已被更新的桌面升级：请升级 cc-panes-web)"
        }
        ReadOnlyReason::NotWal => {
            "data.db is not in WAL mode: start the CC-Panes desktop app once to initialise it"
        }
        ReadOnlyReason::FileNotWritable => "data.db is not writable by the cc-panes-web process",
        ReadOnlyReason::VerificationFailed => {
            "cc-panes-web could not verify the data.db schema version; retrying"
        }
    }
}

/// 只读原因的机器可读标签（`503 DB_READ_ONLY` 的 `reason` 字段、`/api/health`）。
pub fn reason_label(reason: ReadOnlyReason) -> &'static str {
    match reason {
        ReadOnlyReason::SchemaOlder => "schemaOlder",
        ReadOnlyReason::SchemaNewer => "schemaNewer",
        ReadOnlyReason::NotWal => "notWal",
        ReadOnlyReason::FileNotWritable => "fileNotWritable",
        ReadOnlyReason::VerificationFailed => "verificationFailed",
    }
}

impl DbAccess {
    /// 不受限（migrate 模式、测试）：恒可写，不加锁。
    pub fn unrestricted() -> Self {
        Self { inner: None }
    }

    /// 随附模式：`database` 是 `Database::open_companion` 打开的连接（初始 `query_only = ON`）。
    /// 立即在这条连接上重查一次并套用（探测连接关掉之后库可能已经变了）。
    pub fn companion(
        database: Arc<Database>,
        window: RangeInclusive<i64>,
        initial: FollowerStatus,
    ) -> Result<Self, AppError> {
        if database.follower_status().is_some() {
            return Err(AppError::from(
                "DbAccess::companion needs the companion connection, not a follower",
            ));
        }
        let inner = Arc::new(Inner {
            database,
            window,
            status: Mutex::new(initial),
            transition: Arc::new(RwLock::new(())),
            refreshing: tokio::sync::Mutex::new(()),
        });
        let status = inner.probe();
        inner.apply(status);
        Ok(Self { inner: Some(inner) })
    }

    /// 是否门控（随附模式）。
    pub fn is_restricted(&self) -> bool {
        self.inner.is_some()
    }

    /// 最近一次确认的状态；不受限时为 `None`。
    pub fn status(&self) -> Option<FollowerStatus> {
        self.inner.as_ref().map(|inner| inner.cached())
    }

    /// 按缓存状态判断现在能不能写（后台任务用；不受限时恒为 `true`）。
    pub fn is_writable(&self) -> bool {
        self.status()
            .is_none_or(|status| status.access == FollowerAccess::ReadWrite)
    }

    /// 给后台写库任务的开关（`set_background_write_gate`）。
    pub fn background_gate(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let access = self.clone();
        move || access.is_writable()
    }

    /// 重查一次并按需切换权限；不受限时返回 `None`。
    ///
    /// 权限有变化时先拿写锁（等在途的 `DbWrite` 请求结束），在锁内再查一次再套用。
    pub async fn refresh(&self) -> Option<FollowerStatus> {
        let inner = self.inner.clone()?;
        let _serial = inner.refreshing.lock().await;
        let probed = run_blocking(&inner, Inner::probe).await;
        if probed.access == inner.cached().access {
            inner.set_cached(probed);
            return Some(probed);
        }
        let _exclusive = inner.transition.write().await;
        Some(run_blocking(&inner, |inner| inner.apply(inner.probe())).await)
    }

    /// `DbWrite` 请求的入口：可写时返回许可（handler 结束前不要丢），只读时返回当前状态。
    /// 缓存为只读时先当场重查一次。
    pub async fn begin_write(&self) -> Result<WritePermit, FollowerStatus> {
        let Some(inner) = self.inner.as_ref() else {
            return Ok(None);
        };
        let permit = inner.transition.clone().read_owned().await;
        if inner.cached().access == FollowerAccess::ReadWrite {
            return Ok(Some(permit));
        }
        drop(permit);
        self.refresh().await;
        let permit = inner.transition.clone().read_owned().await;
        let status = inner.cached();
        if status.access == FollowerAccess::ReadWrite {
            Ok(Some(permit))
        } else {
            Err(status)
        }
    }

    /// 后台每 `every` 重查一次（不受限时什么都不做）。
    pub fn spawn_refresher(&self, every: Duration) {
        if self.inner.is_none() {
            return;
        }
        let access = self.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                access.refresh().await;
            }
        });
    }

    /// `/api/health` 里的字段（公开探针：只给版本号和原因，不给路径）。
    pub fn health_fields(&self) -> serde_json::Value {
        let status = self.status();
        let reason = status.and_then(|status| match status.access {
            FollowerAccess::ReadWrite => None,
            FollowerAccess::ReadOnly(reason) => Some(reason_label(reason)),
        });
        serde_json::json!({
            "dbReadOnly": reason.is_some(),
            "dbReadOnlyReason": reason,
            "schemaVersion": status.map(|status| status.schema_version),
        })
    }
}

async fn run_blocking(
    inner: &Arc<Inner>,
    f: impl FnOnce(&Inner) -> FollowerStatus + Send + 'static,
) -> FollowerStatus {
    let task_inner = inner.clone();
    match tokio::task::spawn_blocking(move || f(&task_inner)).await {
        Ok(status) => status,
        Err(error) => {
            warn!(err = %error, "data.db access re-check task failed; treating it as read-only");
            let status = FollowerStatus {
                access: FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed),
                ..inner.cached()
            };
            inner.set_cached(status);
            status
        }
    }
}

impl Inner {
    fn cached(&self) -> FollowerStatus {
        *self.status.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set_cached(&self, status: FollowerStatus) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = status;
    }

    /// 读版本并按窗口判定（阻塞）。读不出来按 `VerificationFailed` 处理。
    fn probe(&self) -> FollowerStatus {
        let cached = self.cached();
        let status = |schema_version, access| FollowerStatus {
            schema_version,
            min: *self.window.start(),
            max: *self.window.end(),
            access,
        };
        let version = match self.database.read_schema_version() {
            Ok(version) => version,
            Err(error) => {
                warn!(err = %error, "Failed to re-read the data.db schema version");
                return status(
                    cached.schema_version,
                    FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed),
                );
            }
        };
        let access = match SchemaPosition::classify(version, &self.window) {
            SchemaPosition::Older => FollowerAccess::ReadOnly(ReadOnlyReason::SchemaOlder),
            SchemaPosition::Newer => FollowerAccess::ReadOnly(ReadOnlyReason::SchemaNewer),
            SchemaPosition::InWindow => match self.database.main_handle_is_read_only() {
                Ok(false) => FollowerAccess::ReadWrite,
                Ok(true) => FollowerAccess::ReadOnly(ReadOnlyReason::FileNotWritable),
                Err(error) => {
                    warn!(err = %error, "Failed to inspect the data.db handle");
                    FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed)
                }
            },
        };
        status(version, access)
    }

    /// 把 `status` 套到连接上（`query_only`）并写进缓存（阻塞）。调用方持有切换写锁，
    /// 或者还在构造期（没有任何请求）。`query_only` 设不上时按只读处理并再尝试关死。
    fn apply(&self, mut status: FollowerStatus) -> FollowerStatus {
        let writable = status.access == FollowerAccess::ReadWrite;
        if let Err(error) = self.database.set_query_only(!writable) {
            warn!(err = %error, writable, "Failed to switch data.db query_only; treating it as read-only");
            let _ = self.database.set_query_only(true);
            status.access = FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed);
        }
        let previous = self.cached();
        if previous.access != status.access {
            info!(
                from = ?previous.access,
                to = ?status.access,
                schema_version = status.schema_version,
                "cc-panes-web data.db access changed"
            );
        }
        self.set_cached(status);
        status
    }
}

#[cfg(test)]
#[path = "db_access_tests.rs"]
mod tests;
