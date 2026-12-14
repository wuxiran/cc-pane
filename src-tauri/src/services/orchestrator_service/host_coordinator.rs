//! 桌面侧宿主协调（docs/123 §3.4，route B S8a）。**只在 `orchestrator.host = auto` 时用**；
//! 默认 `desktop` 下 `lib.rs` 照旧直接调 `start()`，这里的代码一行都不跑。
//!
//! auto 下桌面先看租约再决定要不要起自己的编排监听：
//! - 租约在别人手里（活着）→ 不起，作为 UI 提供者经 S7 控制 WS 挂在 daemon 上，过一会再看；
//! - 租约空着（或过期）：
//!   - daemon 不存在 / 是旧 daemon / 明确不当宿主 → 桌面以 S1 身份申请租约，拿到就起；
//!   - daemon 可能会当宿主（正在启动、正在申请、等我们 hello）或暂时问不到 → 先让它
//!     [`DEFER_WINDOW`]，过了还空着桌面再申请。
//! - 租约是自己的（同一 `app_instance_id`）→ 直接起（续租）。
//!
//! 桌面先拿到租约再 `start()`，并把拿到的 fence 作为 [`DesktopHostTerm`] 交给 `start()`：
//! auto 下的桌面**整个任期都按这个 fence 执行**（不走 S1 只记日志、会重新申请的心跳）——
//! 发布 manifest 之前、起驱动器之前各对数据库核对一次，续租失败就停服务（关监听、
//! abort 驱动器、退役 manifest）。默认 `desktop` 不经过这里，S1 路径不变。
//!
//! 取消：句柄在线程起来之前就登记到 `OrchestratorService`；申请前、`start()` 前各查一次，
//! `start()` 与 `shutdown()` 在同一把锁下互斥（见 `OrchestratorService::start_host_term`）。
//!
//! 起之前采纳 manifest 里的会话 token：daemon 当宿主期间可能换过 token，
//! daemon 期间启动的 CLI 会话拿的是 manifest 里的值。
//!
//! 桌面当宿主后不会在运行中把宿主交还 daemon（桌面 → daemon 的运行期交接留给 S8b/S9）。

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cc_panes_core::models::orchestration_lease::{
    lease_vacancy, AcquireOutcome, LeaseFence, LeaseRow, LeaseVacancy, ORCHESTRATION_LEASE_NAME,
};
use cc_panes_core::repository::LeaseRepository;
use cc_panes_core::services::{
    LeaseService, TerminalDaemonStatus, DAEMON_CAPABILITY_ORCHESTRATOR_HOST,
};
use chrono::{DateTime, Utc};
use tracing::{info, warn};

/// daemon 可能会当宿主时，空着的租约先让它这么久。
pub(crate) const DEFER_WINDOW: Duration = Duration::from_secs(10);
/// 等待期间多久再看一次。
pub(crate) const POLL: Duration = Duration::from_secs(2);

/// 从 daemon 状态读出来的「它会不会当宿主」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DaemonHint {
    /// 没有 daemon（进程内终端后端）。
    Absent,
    /// daemon 不认识 route B（没有 `orchestrator_host_v1`）。
    Legacy,
    /// daemon 认识 route B 但不会当宿主（没被要求、硬关、开关、窗口、在给桌面让路……）。
    NotEligible,
    /// daemon 正在当宿主，或正在启动 / 申请 / 等我们 hello。
    Eligible,
    /// daemon 在，但状态问不到。
    Unreachable,
}

/// 把 `/api/daemon/status` 的结果归类。`None` = 没有 daemon。
pub(crate) fn daemon_hint(status: Option<Result<TerminalDaemonStatus, String>>) -> DaemonHint {
    let status = match status {
        None => return DaemonHint::Absent,
        Some(Err(_)) => return DaemonHint::Unreachable,
        Some(Ok(status)) => status,
    };
    let capable = status
        .capabilities
        .iter()
        .any(|capability| capability == DAEMON_CAPABILITY_ORCHESTRATOR_HOST);
    let Some(detail) = status.orchestrator.filter(|_| capable) else {
        return DaemonHint::Legacy;
    };
    if !detail.enabled {
        return DaemonHint::NotEligible;
    }
    if detail.host {
        return DaemonHint::Eligible;
    }
    match detail.phase.as_str() {
        "starting" | "acquiring" | "binding" => DaemonHint::Eligible,
        "standby" if detail.reason.as_deref() == Some("awaitingHello") => DaemonHint::Eligible,
        _ => DaemonHint::NotEligible,
    }
}

/// 一轮判定的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// 申请租约，拿到就起编排监听。
    Acquire,
    /// 先不起（原因码，日志用）。
    Wait(&'static str),
}

/// 纯判定。`vacant_for` = 租约已连续空着（或读不到）多久。
pub(crate) fn decide(
    row: Option<&LeaseRow>,
    own_id: &str,
    now: DateTime<Utc>,
    hint: DaemonHint,
    vacant_for: Duration,
    defer_window: Duration,
) -> Step {
    if let Some(row) = row {
        if row.owner_id.as_deref() == Some(own_id) {
            return Step::Acquire;
        }
        if lease_vacancy(row, now) == LeaseVacancy::Live {
            return Step::Wait("leaseHeld");
        }
    }
    match hint {
        DaemonHint::Absent | DaemonHint::Legacy | DaemonHint::NotEligible => Step::Acquire,
        DaemonHint::Eligible | DaemonHint::Unreachable if vacant_for >= defer_window => {
            Step::Acquire
        }
        DaemonHint::Eligible => Step::Wait("daemonMayHost"),
        DaemonHint::Unreachable => Step::Wait("daemonUnreachable"),
    }
}

/// auto 下桌面的一个宿主任期：协调器申请到的 fence。`start()` 拿它守住整个任期。
#[derive(Clone)]
pub(crate) struct DesktopHostTerm {
    pub service: Arc<LeaseService>,
    pub fence: LeaseFence,
    /// 申请到这个 fence 的 grant 是否 clean 交接（`allows_exclusive_startup`，S8b-4）：
    /// 决定驱动器的启动恢复模式，不看 enforce。
    pub exclusive_startup: bool,
}

impl DesktopHostTerm {
    /// 协调器用 `service` 申请到 `fence` 之后调：`exclusive_startup` 取自那次 grant。
    pub(crate) fn acquired(service: Arc<LeaseService>, fence: LeaseFence) -> Self {
        let exclusive_startup = service.grant_allows_exclusive_startup(&fence);
        Self {
            service,
            fence,
            exclusive_startup,
        }
    }

    /// 对数据库核对：这个 fence 还持有租约吗？查不清按「不是」（fail closed）。
    pub(crate) async fn still_ours(&self) -> bool {
        let service = self.service.clone();
        let fence = self.fence.clone();
        matches!(
            tokio::task::spawn_blocking(move || service.holds_fence(&fence)).await,
            Ok(Ok(true))
        )
    }
}

/// 协调循环看世界的方式（测试里换成假的）。
pub(crate) trait HostWorld: Send + Sync {
    fn own_id(&self) -> String;
    /// 租约行；读不到返回 `None`（按「空着」处理，但仍先让 daemon）。
    fn lease_row(&self) -> Option<LeaseRow>;
    fn daemon_hint(&self) -> DaemonHint;
    /// 以桌面身份申请。`Some(fence)` = 拿到了。
    fn acquire(&self) -> Option<LeaseFence>;
    /// 拿到之后又不起了（被取消）：unclean 交还。
    fn abandon(&self, fence: &LeaseFence);
}

/// 生产环境：桌面的 data.db 租约仓库 + daemon 状态。
pub(crate) struct DesktopWorld {
    pub lease: Arc<LeaseService>,
    pub repo: LeaseRepository,
    pub daemon_status: Box<dyn Fn() -> Option<Result<TerminalDaemonStatus, String>> + Send + Sync>,
}

impl HostWorld for DesktopWorld {
    fn own_id(&self) -> String {
        self.lease.owner().id.clone()
    }

    fn lease_row(&self) -> Option<LeaseRow> {
        match self.repo.read(ORCHESTRATION_LEASE_NAME) {
            Ok(row) => row,
            Err(error) => {
                warn!(%error, "[orchestrator] host coordinator could not read the lease");
                None
            }
        }
    }

    fn daemon_hint(&self) -> DaemonHint {
        daemon_hint((self.daemon_status)())
    }

    fn acquire(&self) -> Option<LeaseFence> {
        match self.lease.acquire() {
            Ok(AcquireOutcome::Acquired(grant)) => {
                info!(
                    epoch = grant.fence.epoch,
                    "[orchestrator] desktop acquired the orchestration lease"
                );
                Some(grant.fence)
            }
            Ok(AcquireOutcome::HeldByOther(_)) => None,
            Err(error) => {
                warn!(%error, "[orchestrator] host coordinator lease acquire failed");
                None
            }
        }
    }

    fn abandon(&self, fence: &LeaseFence) {
        if let Err(error) = self.lease.release_fence(fence, false) {
            warn!(%error, "[orchestrator] could not hand back the unused lease; it expires in 30 s");
        }
    }
}

/// 协调循环怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoordinatorExit {
    Started,
    Cancelled,
}

/// 跑协调循环直到起了编排监听或被取消。阻塞调用者线程。
pub(crate) fn run(
    world: &dyn HostWorld,
    cancel: &Receiver<()>,
    poll: Duration,
    defer_window: Duration,
    start: impl FnOnce(LeaseFence) -> bool,
) -> CoordinatorExit {
    let cancelled = || match cancel.try_recv() {
        Err(mpsc::TryRecvError::Empty) => false,
        Ok(()) | Err(mpsc::TryRecvError::Disconnected) => true,
    };
    let own_id = world.own_id();
    let mut vacant_since: Option<Instant> = None;
    let mut last_wait: Option<&'static str> = None;
    loop {
        let row = world.lease_row();
        let live_elsewhere = row.as_ref().is_some_and(|row| {
            row.owner_id.as_deref() != Some(own_id.as_str())
                && lease_vacancy(row, Utc::now()) == LeaseVacancy::Live
        });
        let vacant_for = if live_elsewhere {
            vacant_since = None;
            Duration::ZERO
        } else {
            vacant_since.get_or_insert_with(Instant::now).elapsed()
        };
        let step = decide(
            row.as_ref(),
            &own_id,
            Utc::now(),
            world.daemon_hint(),
            vacant_for,
            defer_window,
        );
        match step {
            Step::Acquire => {
                // 取消可能在查状态 / 读租约时到达：申请之前再看一次。
                if cancelled() {
                    return CoordinatorExit::Cancelled;
                }
                if let Some(fence) = world.acquire() {
                    if cancelled() {
                        world.abandon(&fence);
                        return CoordinatorExit::Cancelled;
                    }
                    info!("[orchestrator] desktop takes the orchestration host role");
                    // `start` 在与 shutdown 互斥的锁下再查一次；返回 false = 已在关停。
                    if start(fence.clone()) {
                        return CoordinatorExit::Started;
                    }
                    world.abandon(&fence);
                    return CoordinatorExit::Cancelled;
                }
                last_wait = Some("acquireRefused");
            }
            Step::Wait(reason) => {
                if last_wait != Some(reason) {
                    info!(
                        reason,
                        "[orchestrator] not starting the orchestrator listener yet"
                    );
                }
                last_wait = Some(reason);
            }
        }
        match cancel.recv_timeout(poll) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return CoordinatorExit::Cancelled,
        }
    }
}

/// 后台协调线程的句柄；`cancel()`（或丢掉）就停。
pub(crate) struct CoordinatorHandle {
    cancel: Option<Sender<()>>,
}

impl CoordinatorHandle {
    pub(crate) fn cancel(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

impl Drop for CoordinatorHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// 先建取消通道（句柄要在线程起来之前登记好，见模块文档）。
pub(crate) fn channel() -> (CoordinatorHandle, Receiver<()>) {
    let (cancel, cancelled) = mpsc::channel();
    (
        CoordinatorHandle {
            cancel: Some(cancel),
        },
        cancelled,
    )
}

/// 在 `thread::Builder` 线程上跑 [`run`]。
pub(crate) fn spawn(
    cancelled: Receiver<()>,
    world: Box<dyn HostWorld>,
    start: Box<dyn FnOnce(LeaseFence) -> bool + Send>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("cc-panes-host-coordinator".to_string())
        .spawn(move || {
            let exit = run(world.as_ref(), &cancelled, POLL, DEFER_WINDOW, start);
            info!(?exit, "[orchestrator] host coordinator finished");
        })?;
    Ok(())
}

// ---- `start()` 里 auto 任期的守卫（默认 `desktop` 下 `term` 恒为 None，全部空操作） ----

/// auto 任期的续租（只续这个 fence，失败即任期结束，见 `TermHeartbeat`）。
pub(crate) fn spawn_term_heartbeat(
    term: Option<&DesktopHostTerm>,
) -> Option<cc_panes_core::services::TermHeartbeat> {
    term.map(|term| {
        cc_panes_core::services::TermHeartbeat::spawn(
            term.service.clone(),
            term.fence.clone(),
            cc_panes_core::models::orchestration_lease::LEASE_HEARTBEAT_INTERVAL,
        )
    })
}

/// S4：auto 任期交给 workflow 服务的租约。服务就是申请到任期的那个实例，缓存的 fence
/// 即任期 fence；默认路径（无任期）为 None，由 S1 租约任务提供。
///
/// S8b-4：启动恢复按任期的 grant 选（`LeaseStartup::Term`）——clean 交接才
/// `ExclusiveStartup`，否则 `Shared`，**不看 enforce**：桌面与 daemon 轮流当宿主，
/// 「单实例即独占」在 auto 下不成立。
pub(crate) fn term_workflow_lease(
    term: Option<&DesktopHostTerm>,
    enforce: bool,
) -> Option<cc_panes_core::services::WorkflowLease> {
    term.map(|term| cc_panes_core::services::WorkflowLease {
        service: term.service.clone(),
        enforce,
        startup: cc_panes_core::services::LeaseStartup::Term {
            exclusive_startup: term.exclusive_startup,
        },
    })
}

/// 发布 manifest / 起驱动器之前：auto 任期必须仍持有租约（查数据库）。没有任期 = 默认路径，放行。
pub(crate) async fn term_still_ours(term: Option<&DesktopHostTerm>, before: &str) -> bool {
    let Some(term) = term else {
        return true;
    };
    if term.still_ours().await {
        return true;
    }
    warn!(
        epoch = term.fence.epoch,
        "[orchestrator] orchestration lease lost before {before}; not serving"
    );
    false
}

/// 服务器的停止信号：应用关停，或（auto 任期）续租失败。续租失败时先 `on_lost`
/// （abort 驱动器），再让服务器停。
pub(crate) async fn shutdown_or_lost(
    shutdown: impl std::future::Future<Output = ()>,
    lost: Option<tokio::sync::watch::Receiver<bool>>,
    on_lost: impl FnOnce(),
) {
    let Some(mut lost) = lost else {
        shutdown.await;
        return;
    };
    tokio::select! {
        _ = shutdown => {}
        changed = lost.wait_for(|lost| *lost) => {
            if changed.is_ok() {
                warn!("[orchestrator] orchestration lease lost; closing the listener and stopping the driver");
                on_lost();
            }
        }
    }
}

/// 失去租约后，在途连接（例如长连的 MCP SSE 流）最多再给这么久收尾，然后强制关闭。
pub(crate) const LOST_TERM_DRAIN: Duration = Duration::from_secs(2);

/// 跑服务器（已挂好 graceful 停止信号的 `axum::serve` future）。auto 任期续租失败时：
/// **立即** `on_lost`（退役 manifest、状态置失败、停驱动器与监督任务），不等连接排空；
/// 然后 graceful 最多等 `drain`，到时丢掉 serve future（监听随之关闭；剩下的连接任务随
/// 编排 runtime 结束被取消）。默认路径（无任期）原样等服务器结束。
pub(crate) async fn serve_term<F>(
    serve: F,
    lost: Option<tokio::sync::watch::Receiver<bool>>,
    on_lost: impl FnOnce(),
    drain: Duration,
) -> std::io::Result<()>
where
    F: std::future::Future<Output = std::io::Result<()>>,
{
    let Some(mut lost) = lost else {
        return serve.await;
    };
    let mut serve = std::pin::pin!(serve);
    tokio::select! {
        result = &mut serve => return result,
        changed = async { lost.wait_for(|lost| *lost).await.is_ok() } => {
            if !changed {
                // 心跳任务没了却没报失去：照默认路径等服务器结束。
                return serve.await;
            }
        }
    }
    on_lost();
    match tokio::time::timeout(drain, &mut serve).await {
        Ok(result) => result,
        Err(_) => {
            warn!(
                "[orchestrator] connections still open {} ms after the lease was lost; closing them",
                drain.as_millis()
            );
            Ok(())
        }
    }
}

/// auto 任期结束：停续租，unclean 交还（桌面不排空，同 S1），有上限。
pub(crate) async fn end_term(heartbeat: Option<cc_panes_core::services::TermHeartbeat>) {
    if let Some(heartbeat) = heartbeat {
        match tokio::time::timeout(Duration::from_secs(7), heartbeat.stop_and_release(false)).await
        {
            Ok(Ok(true)) => info!("[orchestrator] orchestration lease released (unclean)"),
            Ok(Ok(false)) => info!("[orchestrator] orchestration lease was not ours at exit"),
            Ok(Err(error)) => {
                warn!(%error, "[orchestrator] lease release failed; it expires in 30 s")
            }
            Err(_) => warn!("[orchestrator] lease release timed out; it expires in 30 s"),
        }
    }
}

#[cfg(test)]
#[path = "host_coordinator_tests.rs"]
mod tests;
