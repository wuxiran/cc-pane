//! 编排宿主租约（docs/123 §5.2，route B S1）：桌面编排 `start()` 在驱动器起来之前申请
//! `orchestration_leases` 租约，每 10 秒心跳，退出时释放。
//!
//! S1 行为中性：桌面今天就是唯一宿主，拿不到租约也照常起驱动器、照常写编排表，
//! 只记日志。`orchestrator.leaseEnforce`（默认关）在 S1 同样不拦截，只把「租约在别人
//! 手里」从 info 提到 warn；真正按租约放行 / 拦截由 S4（fencing）、S8（daemon 宿主）接上。
//!
//! 时序（codex S1 审阅 4、5）：
//! - [`start_desktop_lease`] 等**第一次申请结束**（拿到、被拒或出错都算）才返回，驱动器在它之后起；
//! - [`spawn_release_on_cancel`]：应用退出发出 cancel 时，**不等 axum 优雅排空**，直接 abort
//!   驱动器 → 停心跳（等在途的数据库调用）→ 释放 → 回执；`OrchestratorService::shutdown`
//!   最多等 [`RELEASE_ACK_TIMEOUT`] 拿这个回执。服务器意外停下（没有 cancel）时，
//!   由 `start()` 在 serve 返回后调 [`LeaseShutdown::finish`] 释放。
use super::*;
use cc_panes_core::models::orchestration_lease::{
    LeaseOwner, LeaseOwnerKind, ORCHESTRATOR_PROTOCOL,
};
use cc_panes_core::repository::LeaseRepository;
use cc_panes_core::services::{LeaseHeartbeat, LeaseService};
use std::time::Duration;

/// 第一次申请最多等这么久（SQLite busy_timeout 是 5 秒，再留余量）；超时照常起驱动器。
pub(super) const FIRST_ATTEMPT_WAIT: Duration = Duration::from_secs(10);
/// `shutdown()` 等释放回执的上限。
pub(super) const RELEASE_ACK_TIMEOUT: Duration = Duration::from_secs(2);

/// 正在心跳的桌面租约。
pub(super) struct DesktopLease {
    heartbeat: LeaseHeartbeat,
}

/// 桌面的租约身份：本进程的 `app_instance_id`、pid、编排 `startedAt`（与 manifest 一致）。
pub(super) fn desktop_lease_owner(started_at: u64) -> LeaseOwner {
    LeaseOwner {
        id: cc_panes_core::services::app_instance_id().to_string(),
        kind: LeaseOwnerKind::Desktop,
        pid: std::process::id(),
        started_at: i64::try_from(started_at).unwrap_or(i64::MAX),
        protocol: ORCHESTRATOR_PROTOCOL,
    }
}

/// 起心跳，并等第一次申请结束后返回（之后才能起驱动器）。必须在编排 runtime 里调用。
/// 拿不到租约仓库（未 manage）时返回 None，编排照常运行。
pub(super) async fn start_desktop_lease(
    repo: Option<Arc<LeaseRepository>>,
    owner: LeaseOwner,
    enforce: bool,
) -> Option<DesktopLease> {
    let Some(repo) = repo else {
        warn!("[orchestrator] lease repository not managed; running without a host lease");
        return None;
    };
    info!(
        owner = %owner.id,
        enforce,
        "[orchestrator] starting orchestration lease heartbeat (S1: log only, never blocks)"
    );
    let service = Arc::new(LeaseService::new((*repo).clone(), owner));
    let mut heartbeat = LeaseHeartbeat::spawn(service, enforce);
    if tokio::time::timeout(FIRST_ATTEMPT_WAIT, heartbeat.first_attempt())
        .await
        .is_err()
    {
        warn!("[orchestrator] first lease attempt still running after {FIRST_ATTEMPT_WAIT:?}; starting anyway (S1)");
    }
    Some(DesktopLease { heartbeat })
}

impl DesktopLease {
    /// 停心跳（等在途调用结束）并释放，`released_clean = 1`。
    pub(super) async fn stop(self) {
        match self.heartbeat.stop_and_release().await {
            Ok(true) => info!("[orchestrator] orchestration lease released"),
            Ok(false) => info!("[orchestrator] orchestration lease was not held at shutdown"),
            Err(error) => warn!("[orchestrator] could not release orchestration lease: {error}"),
        }
    }

    #[cfg(test)]
    pub(super) fn service(&self) -> &Arc<LeaseService> {
        self.heartbeat.service()
    }
}

/// 退出路径上的租约：cancel 触发释放，或 serve 返回后由 [`Self::finish`] 释放，只释放一次。
pub(super) struct LeaseShutdown {
    slot: Arc<tokio::sync::Mutex<Option<DesktopLease>>>,
    watcher: tokio::task::JoinHandle<()>,
}

/// cancel（应用退出）一到就释放租约并发回执，不等 axum 优雅排空：
/// 先 abort 驱动器（不再有编排写入），再停心跳、释放。没有租约时立即丢掉回执发送端，
/// `shutdown()` 也就不必等。
pub(super) fn spawn_release_on_cancel(
    lease: Option<DesktopLease>,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    driver: Option<tokio::task::AbortHandle>,
    ack: std::sync::mpsc::Sender<()>,
) -> LeaseShutdown {
    let has_lease = lease.is_some();
    let slot = Arc::new(tokio::sync::Mutex::new(lease));
    let watched = slot.clone();
    let watcher = tokio::spawn(async move {
        if !has_lease {
            drop(ack);
            return;
        }
        if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
            return;
        }
        if let Some(driver) = driver {
            driver.abort();
        }
        let lease = watched.lock().await.take();
        if let Some(lease) = lease {
            lease.stop().await;
        }
        let _ = ack.send(());
    });
    LeaseShutdown { slot, watcher }
}

impl LeaseShutdown {
    /// serve 返回后调用：cancel 路径已释放就什么也不做，否则（服务器意外停下）在这里释放。
    pub(super) async fn finish(self) {
        let lease = self.slot.lock().await.take();
        if let Some(lease) = lease {
            self.watcher.abort();
            lease.stop().await;
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReleaseAck {
    Released,
    /// 没有租约要释放，或编排线程已经结束。
    NothingToWaitFor,
    TimedOut,
}

/// `shutdown()` 用：最多等 `timeout` 拿释放回执（同步等待，退出路径不在 async 上下文里）。
pub(super) fn wait_release_ack(
    ack: &std::sync::mpsc::Receiver<()>,
    timeout: Duration,
) -> ReleaseAck {
    match ack.recv_timeout(timeout) {
        Ok(()) => ReleaseAck::Released,
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => ReleaseAck::NothingToWaitFor,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => ReleaseAck::TimedOut,
    }
}

#[cfg(test)]
#[path = "lease_tests.rs"]
mod tests;
