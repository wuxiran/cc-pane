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
//! 桌面先拿到租约再 `start()`：`start()` 内部的 S1 租约任务用同一个持有者身份申请，
//! 是续租而不是新任期，所以「租约 → 端口 → manifest」的顺序对桌面同样成立。
//!
//! 起之前采纳 manifest 里的会话 token：daemon 当宿主期间可能换过 token，
//! daemon 期间启动的 CLI 会话拿的是 manifest 里的值。
//!
//! 桌面当宿主后不会在运行中把宿主交还 daemon（桌面 → daemon 的运行期交接留给 S8b/S9）。

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cc_panes_core::models::orchestration_lease::{
    lease_vacancy, AcquireOutcome, LeaseRow, LeaseVacancy, ORCHESTRATION_LEASE_NAME,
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

/// 协调循环看世界的方式（测试里换成假的）。
pub(crate) trait HostWorld: Send + Sync {
    fn own_id(&self) -> String;
    /// 租约行；读不到返回 `None`（按「空着」处理，但仍先让 daemon）。
    fn lease_row(&self) -> Option<LeaseRow>;
    fn daemon_hint(&self) -> DaemonHint;
    /// 以桌面身份申请。`true` = 拿到了。
    fn acquire(&self) -> bool;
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

    fn acquire(&self) -> bool {
        match self.lease.acquire() {
            Ok(AcquireOutcome::Acquired(grant)) => {
                info!(
                    epoch = grant.fence.epoch,
                    "[orchestrator] desktop acquired the orchestration lease"
                );
                true
            }
            Ok(AcquireOutcome::HeldByOther(_)) => false,
            Err(error) => {
                warn!(%error, "[orchestrator] host coordinator lease acquire failed");
                false
            }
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
    start: impl FnOnce(),
) -> CoordinatorExit {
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
                if world.acquire() {
                    info!("[orchestrator] desktop takes the orchestration host role");
                    start();
                    return CoordinatorExit::Started;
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

/// 在 `thread::Builder` 线程上跑 [`run`]。
pub(crate) fn spawn(
    world: Box<dyn HostWorld>,
    start: Box<dyn FnOnce() + Send>,
) -> std::io::Result<CoordinatorHandle> {
    let (cancel, cancelled) = mpsc::channel();
    std::thread::Builder::new()
        .name("cc-panes-host-coordinator".to_string())
        .spawn(move || {
            let exit = run(world.as_ref(), &cancelled, POLL, DEFER_WINDOW, start);
            info!(?exit, "[orchestrator] host coordinator finished");
        })?;
    Ok(CoordinatorHandle {
        cancel: Some(cancel),
    })
}

#[cfg(test)]
#[path = "host_coordinator_tests.rs"]
mod tests;
