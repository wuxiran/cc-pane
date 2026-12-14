//! 编排宿主租约（docs/123 §5.2，route B S1）：桌面编排 `start()` 持有
//! `orchestration_leases` 租约并每 10 秒心跳，退出时**不 clean 地**释放。
//!
//! S1 行为中性：桌面今天就是唯一宿主，拿不到租约也照常起驱动器、照常写编排表，只记日志。
//! `orchestrator.leaseEnforce`（默认关）在 S1 同样不拦截，只把「租约在别人手里」从 info
//! 提到 warn；按租约放行 / 拦截由 S4、S8 接上。
//!
//! 时序（Codex S1 第二轮审阅）：
//! - **不推迟对外服务。** [`start_desktop_lease`] 是同步的，只起任务不等待；服务器照常
//!   立即 serve。只有驱动器经 [`spawn_gated_driver`] 等第一次申请结束（上限
//!   [`FIRST_ATTEMPT_WAIT`]），且等待期间收到 cancel 就不再起驱动器。
//! - **S1 不做 clean 释放。** abort 驱动器不等于排空，所以退出时只做 unclean 释放：
//!   清掉持有者、`released_clean` 保持 0。下一个持有者立即可取（重启快），但不会
//!   被告知「已排空」。clean 释放 + 排空是 S8 的事。
//! - **一个任务拥有租约。** 租约任务由 cancel 或服务器结束（[`DesktopLeaseRun::finish`]）
//!   任一触发，停心跳（等在途 tick）→ unclean 释放（上限 [`RELEASE_WAIT`]），返回带类型
//!   的 [`LeaseExit`]。`start()` 在 runtime 结束前总会 join 它。退出路径不做同步等待：
//!   释放是尽力而为，来不及就等 30 秒过期。
use super::*;
use cc_panes_core::models::orchestration_lease::{
    LeaseOwner, LeaseOwnerKind, LEASE_HEARTBEAT_INTERVAL, ORCHESTRATOR_PROTOCOL,
};
use cc_panes_core::repository::LeaseRepository;
use cc_panes_core::services::{LeaseHeartbeat, LeaseService};
use std::time::Duration;
use tokio::sync::{oneshot, watch};
use tokio::task::{AbortHandle, JoinHandle};

/// 驱动器最多等第一次申请这么久（SQLite busy_timeout 5 秒，再留余量）；超时照常起。
pub(super) const FIRST_ATTEMPT_WAIT: Duration = Duration::from_secs(10);
/// 停心跳 + 释放的上限（含等在途 tick）。
pub(super) const RELEASE_WAIT: Duration = Duration::from_secs(7);

/// 租约任务的结局。只有 `Released` 才算「释放了」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LeaseExit {
    /// unclean 释放成功（持有者已清，`released_clean = 0`）。
    Released,
    /// 当时租约不是我们的（被接管、从未取得），什么也没改。
    NotOwned,
    /// 释放出错（数据库错误、任务 panic），租约将在 30 秒后过期。
    Failed(String),
    /// 超过 [`RELEASE_WAIT`] 还没结束，租约将在 30 秒后过期。
    Timeout,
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

/// 正在运行的租约任务。
pub(super) struct DesktopLeaseRun {
    service: Arc<LeaseService>,
    enforce: bool,
    first_attempt: watch::Receiver<bool>,
    server_done: Option<oneshot::Sender<()>>,
    task: JoinHandle<LeaseExit>,
}

/// 起租约任务，**不等待**。必须在编排 runtime 里调用。
/// 拿不到租约仓库（未 manage）时返回 None，编排照常运行。
pub(super) fn start_desktop_lease(
    repo: Option<Arc<LeaseRepository>>,
    owner: LeaseOwner,
    enforce: bool,
    cancel: watch::Receiver<bool>,
) -> Option<DesktopLeaseRun> {
    let Some(repo) = repo else {
        warn!("[orchestrator] lease repository not managed; running without a host lease");
        return None;
    };
    info!(
        owner = %owner.id,
        enforce,
        "[orchestrator] starting orchestration lease (S1: log only, never blocks)"
    );
    let service = Arc::new(LeaseService::new((*repo).clone(), owner));
    Some(start_lease_run(
        service,
        enforce,
        LEASE_HEARTBEAT_INTERVAL,
        RELEASE_WAIT,
        cancel,
    ))
}

/// [`start_desktop_lease`] 的可测版本：心跳周期、释放上限可调。
pub(super) fn start_lease_run(
    service: Arc<LeaseService>,
    enforce: bool,
    period: Duration,
    release_wait: Duration,
    cancel: watch::Receiver<bool>,
) -> DesktopLeaseRun {
    let heartbeat = LeaseHeartbeat::spawn_every(service.clone(), enforce, period);
    let first_attempt = heartbeat.first_attempt_signal();
    let (server_done, server_done_rx) = oneshot::channel();
    let task = tokio::spawn(own_lease(heartbeat, release_wait, cancel, server_done_rx));
    DesktopLeaseRun {
        service,
        enforce,
        first_attempt,
        server_done: Some(server_done),
        task,
    }
}

/// 租约的唯一拥有者：等 cancel 或服务器结束，然后停心跳、unclean 释放。
async fn own_lease(
    heartbeat: LeaseHeartbeat,
    release_wait: Duration,
    mut cancel: watch::Receiver<bool>,
    server_done: oneshot::Receiver<()>,
) -> LeaseExit {
    let cancelled = async move {
        // cancel 发送端被丢掉 ≠ 取消：那就只等服务器结束。
        if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        _ = cancelled => {}
        _ = server_done => {}
    }
    let exit = match tokio::time::timeout(release_wait, heartbeat.stop_and_release_unclean()).await
    {
        Ok(Ok(true)) => LeaseExit::Released,
        Ok(Ok(false)) => LeaseExit::NotOwned,
        Ok(Err(error)) => LeaseExit::Failed(error.to_string()),
        Err(_) => LeaseExit::Timeout,
    };
    match &exit {
        LeaseExit::Released => {
            info!("[orchestrator] orchestration lease released (unclean: S1 does not drain)")
        }
        LeaseExit::NotOwned => info!("[orchestrator] orchestration lease was not ours at exit"),
        LeaseExit::Failed(error) => warn!(
            "[orchestrator] orchestration lease release failed ({error}); it expires in 30 s"
        ),
        LeaseExit::Timeout => warn!(
            "[orchestrator] orchestration lease release timed out after {release_wait:?}; it expires in 30 s"
        ),
    }
    exit
}

impl DesktopLeaseRun {
    /// 交给 workflow 服务的租约（S4）：驱动器 claim 时捕获 epoch，启动时带着它做前检 /
    /// 后检。`enforce` 关时只记 `launch_epoch` 与日志，行为与 S1 相同。
    ///
    /// S8b-4：启动恢复模式 `SingleInstance`——enforce 关时照旧独占；enforce 开时按
    /// 「开启当前持有的那次 grant」选（S1 只做 unclean 释放，所以除了库里第一次申请——种子行是 clean——和前任 daemon
    /// 任期 clean 释放之后，都是 `Shared`）。
    /// enforce 开时心跳在 `Acquired` 上唤醒驱动器（`WorkflowService::set_lease` 装钩子）。
    pub(super) fn workflow_lease(&self) -> cc_panes_core::services::WorkflowLease {
        cc_panes_core::services::WorkflowLease {
            service: self.service.clone(),
            enforce: self.enforce,
            startup: cc_panes_core::services::LeaseStartup::SingleInstance,
        }
    }

    /// 第一次申请是否结束（`true` 之后不会再变）。
    pub(super) fn first_attempt(&self) -> watch::Receiver<bool> {
        self.first_attempt.clone()
    }

    /// 服务器已经停下：触发释放（cancel 已触发过也无妨），并 join 租约任务。
    pub(super) async fn finish(mut self) -> LeaseExit {
        if let Some(done) = self.server_done.take() {
            let _ = done.send(());
        }
        match self.task.await {
            Ok(exit) => exit,
            Err(error) => LeaseExit::Failed(format!("lease task failed: {error}")),
        }
    }

    /// Wait for the lease task to end on its own (cancel path) without signalling
    /// server completion: the sender is kept alive until the task has ended.
    #[cfg(test)]
    pub(super) async fn ended_without_finish(mut self) -> LeaseExit {
        let _server_still_running = self.server_done.take();
        self.task.await.expect("lease task")
    }
}

enum GateState {
    Open(Option<AbortHandle>),
    Closed,
}

/// 驱动器闸门：等第一次申请结束才起驱动器；关闭后不再起，已起的 abort。
pub(super) struct DriverGate {
    state: Arc<std::sync::Mutex<GateState>>,
    waiter: JoinHandle<()>,
}

/// `first_attempt` 为 None（没有租约）时立即起。等待期间 cancel（或闸门关闭）就不起。
pub(super) fn spawn_gated_driver(
    first_attempt: Option<watch::Receiver<bool>>,
    mut cancel: watch::Receiver<bool>,
    wait_cap: Duration,
    spawn: impl FnOnce() -> Option<JoinHandle<()>> + Send + 'static,
) -> DriverGate {
    let state = Arc::new(std::sync::Mutex::new(GateState::Open(None)));
    let gate = state.clone();
    let waiter = tokio::spawn(async move {
        if let Some(mut first) = first_attempt {
            let cancelled = async {
                if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            let attempted = async {
                if tokio::time::timeout(wait_cap, first.wait_for(|done| *done))
                    .await
                    .is_err()
                {
                    warn!("[orchestrator] first lease attempt still running after {wait_cap:?}; starting the driver anyway (S1)");
                }
            };
            tokio::select! {
                biased;
                _ = cancelled => {
                    info!("[orchestrator] cancelled before the first lease attempt finished; workflow driver not started");
                    return;
                }
                _ = attempted => {}
            }
        }
        if *cancel.borrow() {
            return;
        }
        let mut state = gate.lock().unwrap_or_else(|error| error.into_inner());
        if let GateState::Open(slot) = &mut *state {
            *slot = spawn().map(|driver| driver.abort_handle());
        }
    });
    DriverGate { state, waiter }
}

impl DriverGate {
    /// 关闭闸门：还没起就不再起，已经起了就 abort。
    pub(super) fn close(&self) {
        self.waiter.abort();
        let previous = std::mem::replace(
            &mut *self.state.lock().unwrap_or_else(|error| error.into_inner()),
            GateState::Closed,
        );
        if let GateState::Open(Some(driver)) = previous {
            driver.abort();
        }
    }

    #[cfg(test)]
    pub(super) async fn settled(&mut self) {
        let _ = (&mut self.waiter).await;
    }
}

#[cfg(test)]
#[path = "lease_tests.rs"]
mod tests;
