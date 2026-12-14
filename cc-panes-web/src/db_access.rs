//! data.db 写入门控（docs/123「S2b 记录」）。
//!
//! 随附模式下 web 的仓储用一条普通连接（`Database::open_companion`），写入靠两层门控：
//! - **连接层**：只读期间连接保持 `query_only = ON`，漏网的写入在 SQLite 层被拒、不会提交；
//! - **路由层**：[`crate::route_policy`] 把会写 data.db 的路由（`DbWrite`）在 handler 之前拒掉
//!   （`503 DB_READ_ONLY`），避免「文件已删、库记录还在」这类半截操作。
//!
//! 两层之间的竞态（Codex S2 第二轮 #4：预检通过、handler 跑到一半库变只读）用一把
//! `tokio::sync::RwLock` 消掉：每个 `DbWrite` 请求在整个 handler 期间持有读锁（[`WritePermit`]）；
//! 把连接切成 `query_only` 要拿写锁，也就是**等在途的写请求全部结束**。
//! 所以一个已放行的写请求从头到尾看到的都是可写的连接。
//!
//! 「待只读」（Codex S2b 复审 MUST-FIX 2）：发现库该变只读时，**先**把缓存状态改成只读
//! 再去等写锁。从这一刻起新的 `DbWrite` 请求直接 503、后台写库任务直接跳过，不会排在
//! 切换后面；只有已经放行的请求继续用可写连接跑完。缓存（对外的判定）和连接实际状态
//! （`applied_writable`）因此分开记。
//!
//! 状态来源：每 [`REFRESH_INTERVAL`] 重读一次 `MAX(schema_migrations.version)`；缓存为只读时，
//! 写请求会先当场重查一次，桌面刚迁移完就不用等下一个周期。
//!
//! migrate 模式（独立部署、回退开关）是 [`DbAccess::unrestricted`]：不加锁、不门控，行为与 S2b 之前相同。

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cc_panes_core::repository::{
    Database, FollowerAccess, FollowerStatus, ReadOnlyReason, SchemaPosition,
};
use cc_panes_core::services::BackgroundWritePermit;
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
    /// 连接现在是否真的可写（`query_only = OFF`）。「待只读」期间缓存已是只读、这里还是 `true`。
    applied_writable: AtomicBool,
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
        ReadOnlyReason::Switching => {
            "cc-panes-web is switching data.db access right now; retry in a moment"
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
        ReadOnlyReason::Switching => "switching",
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
            applied_writable: AtomicBool::new(false),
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

    /// 按缓存状态判断现在能不能写（不受限时恒为 `true`）。后台写库走许可（`background_gate`），这里只给测试用。
    #[cfg(test)]
    pub fn is_writable(&self) -> bool {
        self.status()
            .is_none_or(|status| status.access == FollowerAccess::ReadWrite)
    }

    /// 给后台写库任务的开关（`set_background_write_gate`）：每次写库前取一个短许可，
    /// 持有期间不会切成只读；只读、待只读或正在切换时不给。
    pub fn background_gate(
        &self,
    ) -> impl Fn() -> Option<BackgroundWritePermit> + Send + Sync + 'static {
        let access = self.clone();
        move || {
            access
                .try_write_now()
                .ok()
                .map(BackgroundWritePermit::holding)
        }
    }

    /// 重查一次并按需切换权限；不受限时返回 `None`。
    ///
    /// 要变只读时先发布「待只读」（缓存立即改为只读），再拿写锁（等在途的 `DbWrite` 请求
    /// 结束），在锁内再查一次再套用到连接上。
    pub async fn refresh(&self) -> Option<FollowerStatus> {
        let inner = self.inner.clone()?;
        let _serial = inner.refreshing.lock().await;
        Some(refresh_serialized(&inner, true).await)
    }

    /// `DbWrite` 请求的入口：可写时返回许可（handler 结束前不要丢），只读时返回当前状态。
    ///
    /// 缓存为只读时当场重查一次（桌面刚迁移完就不用等下一个周期），但**不排队**：
    /// 别的重查正在进行、或者要等在途写请求结束才能切换时，直接按当前缓存拒绝。
    pub async fn begin_write(&self) -> Result<WritePermit, FollowerStatus> {
        let Some(inner) = self.inner.as_ref() else {
            return Ok(None);
        };
        if inner.cached().access != FollowerAccess::ReadWrite {
            if let Ok(_serial) = inner.refreshing.try_lock() {
                refresh_serialized(inner, false).await;
            }
            let status = inner.cached();
            if status.access != FollowerAccess::ReadWrite {
                return Err(status);
            }
        }
        inner.try_permit().map(Some)
    }

    /// 同步、不等待地取一个写许可（后台写库任务每次写之前用）；不受限时 `Ok(None)`。
    /// 规则与 [`DbAccess::begin_write`] 的取锁一步相同，但不做当场重查。
    pub fn try_write_now(&self) -> Result<WritePermit, FollowerStatus> {
        match self.inner.as_ref() {
            None => Ok(None),
            Some(inner) => inner.try_permit().map(Some),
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

/// 调用方持有 `refreshing`。`wait = false` 时不等在途写请求：拿不到写锁就保持当前缓存
/// （「待只读」照样已发布），留给下一次重查。
async fn refresh_serialized(inner: &Arc<Inner>, wait: bool) -> FollowerStatus {
    let probed = run_blocking(inner, Inner::probe).await;
    let writable = probed.access == FollowerAccess::ReadWrite;
    if writable == inner.applied_writable.load(Ordering::SeqCst) {
        inner.set_cached(probed);
        return probed;
    }
    if !writable {
        // 待只读：新请求、后台任务立刻看到只读；在途请求继续用可写连接跑完。
        inner.publish(probed);
    }
    let _exclusive = if wait {
        inner.transition.clone().write_owned().await
    } else {
        match inner.transition.clone().try_write_owned() {
            Ok(guard) => guard,
            Err(_) => return inner.cached(),
        }
    };
    run_blocking(inner, |inner| inner.apply(inner.probe())).await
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

    /// 不等待地取读锁（Codex S2b 第二轮 MEDIUM）：缓存检查和取锁之间，别的任务可能已经
    /// 发布「待只读」并让切换排上写锁；tokio 的 `RwLock` 写者优先，`read_owned().await`
    /// 会排在所有在途许可后面。所以这里只 `try_read_owned`，取不到就按只读拒绝
    /// （切换正在进行：缓存还是可写时原因报 `Switching`），取到后再复查缓存。
    fn try_permit(&self) -> Result<OwnedRwLockReadGuard<()>, FollowerStatus> {
        let cached = self.cached();
        if cached.access != FollowerAccess::ReadWrite {
            return Err(cached);
        }
        let Ok(permit) = self.transition.clone().try_read_owned() else {
            let status = self.cached();
            return Err(match status.access {
                FollowerAccess::ReadWrite => FollowerStatus {
                    access: FollowerAccess::ReadOnly(ReadOnlyReason::Switching),
                    ..status
                },
                FollowerAccess::ReadOnly(_) => status,
            });
        };
        let status = self.cached();
        if status.access == FollowerAccess::ReadWrite {
            Ok(permit)
        } else {
            Err(status)
        }
    }

    fn set_cached(&self, status: FollowerStatus) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = status;
    }

    /// 改缓存并在访问权限变化时记一条日志。
    fn publish(&self, status: FollowerStatus) {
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
        match self.database.set_query_only(!writable) {
            Ok(()) => self.applied_writable.store(writable, Ordering::SeqCst),
            Err(error) => {
                warn!(err = %error, writable, "Failed to switch data.db query_only; treating it as read-only");
                // 关不死时按「可能仍可写」记，下次重查会再试。
                let closed = self.database.set_query_only(true).is_ok();
                self.applied_writable.store(!closed, Ordering::SeqCst);
                status.access = FollowerAccess::ReadOnly(ReadOnlyReason::VerificationFailed);
            }
        }
        self.publish(status);
        status
    }
}

#[cfg(test)]
#[path = "db_access_tests.rs"]
mod tests;
