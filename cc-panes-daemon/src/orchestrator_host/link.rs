//! control 连接与宿主 supervisor 之间的共享状态，挂在 [`OrchestratorControl`] 上。
//!
//! - **桌面连接分类**（§3.4）：每条 `kind=desktop` 的 control 连接记下连上的时刻和
//!   hello 里的 `orchestratorProtocol`。连上超过 hello 超时还没 hello 的算「旧桌面」
//!   （不认识 route B，或者开关为 `desktop`，两者都不发 hello）。
//! - **交接请求**（§3.3 第 1 步）：`POST /api/orchestrator/handover` 记一个时刻，
//!   supervisor 在保持期内让出、不再申请。
//! - **状态细节**：supervisor 写，`/api/daemon/status` 读。
//!
//! 任何变化都推进 `changed` 的代号，supervisor 经 `watch` 订阅，不会丢唤醒。
//!
//! [`OrchestratorControl`]: crate::orchestrator_control::OrchestratorControl

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cc_panes_core::services::DaemonOrchestratorStatus;
use parking_lot::{Mutex, RwLock};
use tokio::sync::watch;

use super::election::DesktopView;

#[derive(Debug, Clone, Copy)]
struct DesktopConn {
    opened: Instant,
    hello_protocol: Option<u32>,
}

pub struct HostLink {
    desktops: Mutex<HashMap<u64, DesktopConn>>,
    handover_requested_at: Mutex<Option<Instant>>,
    detail: RwLock<DaemonOrchestratorStatus>,
    changed: watch::Sender<u64>,
}

impl Default for HostLink {
    fn default() -> Self {
        Self {
            desktops: Mutex::new(HashMap::new()),
            handover_requested_at: Mutex::new(None),
            detail: RwLock::new(DaemonOrchestratorStatus::disabled("notRequested")),
            changed: watch::channel(0).0,
        }
    }
}

impl HostLink {
    fn bump(&self) {
        self.changed.send_modify(|generation| *generation += 1);
    }

    /// supervisor 订阅变化（连接增减、hello、交接请求）。
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// 一条 control 连接建立。只记 `kind=desktop` 的。
    pub fn connection_opened(&self, conn_id: u64, is_desktop: bool) {
        if !is_desktop {
            return;
        }
        self.desktops.lock().insert(
            conn_id,
            DesktopConn {
                opened: Instant::now(),
                hello_protocol: None,
            },
        );
        self.bump();
    }

    /// 桌面发来 `uiProviderHello`（不管是否被接受为 UI 提供者：发 hello 就说明认识
    /// route B）。只认已登记的桌面连接。
    pub fn hello(&self, conn_id: u64, orchestrator_protocol: u32) {
        let mut desktops = self.desktops.lock();
        let Some(conn) = desktops.get_mut(&conn_id) else {
            return;
        };
        conn.hello_protocol = Some(orchestrator_protocol);
        drop(desktops);
        self.bump();
    }

    pub fn connection_closed(&self, conn_id: u64) {
        if self.desktops.lock().remove(&conn_id).is_some() {
            self.bump();
        }
    }

    /// 在 `now` 按 `hello_timeout` 给桌面连接分类；另返回最早一个「未定类 → 旧桌面」的时刻，
    /// supervisor 在那时醒来重判。
    pub fn desktops(
        &self,
        now: Instant,
        hello_timeout: Duration,
    ) -> (DesktopView, Option<Instant>) {
        let mut view = DesktopView::default();
        let mut next_deadline: Option<Instant> = None;
        for conn in self.desktops.lock().values() {
            match conn.hello_protocol {
                Some(protocol) => {
                    view.newest_protocol =
                        Some(view.newest_protocol.map_or(protocol, |p| p.max(protocol)));
                }
                None => {
                    let deadline = conn.opened + hello_timeout;
                    if now >= deadline {
                        view.legacy += 1;
                    } else {
                        view.awaiting_hello += 1;
                        next_deadline = Some(next_deadline.map_or(deadline, |d| d.min(deadline)));
                    }
                }
            }
        }
        (view, next_deadline)
    }

    /// `POST /api/orchestrator/handover`。
    pub fn request_handover(&self) {
        *self.handover_requested_at.lock() = Some(Instant::now());
        self.bump();
    }

    /// 交接请求是否还在保持期内。
    pub fn handover_pending(&self, now: Instant, hold: Duration) -> bool {
        self.handover_requested_at
            .lock()
            .is_some_and(|at| now.saturating_duration_since(at) < hold)
    }

    pub fn detail(&self) -> DaemonOrchestratorStatus {
        self.detail.read().clone()
    }

    pub fn set_detail(&self, detail: DaemonOrchestratorStatus) {
        *self.detail.write() = detail;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktops_are_classified_by_hello_and_age() {
        let link = HostLink::default();
        let timeout = Duration::from_secs(5);
        link.connection_opened(1, true);
        link.connection_opened(2, true);
        link.connection_opened(3, false);
        link.hello(2, 1);
        link.hello(3, 9); // web 连接：没登记，hello 不算
        let now = Instant::now();
        let (view, deadline) = link.desktops(now, timeout);
        assert_eq!(view.awaiting_hello, 1);
        assert_eq!(view.legacy, 0);
        assert_eq!(view.newest_protocol, Some(1));
        assert!(deadline.is_some());

        let (later, _) = link.desktops(now + timeout + Duration::from_millis(1), timeout);
        assert_eq!(
            later.legacy, 1,
            "no hello past the timeout = legacy desktop"
        );

        link.connection_closed(1);
        let (closed, deadline) = link.desktops(now + timeout * 2, timeout);
        assert_eq!(closed.legacy, 0);
        assert_eq!(deadline, None);
    }

    #[test]
    fn changes_bump_the_generation() {
        let link = HostLink::default();
        let rx = link.subscribe();
        let before = *rx.borrow();
        link.connection_opened(7, true);
        link.hello(7, 1);
        link.request_handover();
        link.connection_closed(7);
        assert_eq!(*rx.borrow(), before + 4);
        link.connection_opened(8, false);
        link.connection_closed(8);
        assert_eq!(
            *rx.borrow(),
            before + 4,
            "non-desktop connections are not tracked"
        );
    }

    #[test]
    fn handover_request_expires_after_the_hold() {
        let link = HostLink::default();
        let hold = Duration::from_secs(30);
        assert!(!link.handover_pending(Instant::now(), hold));
        link.request_handover();
        let now = Instant::now();
        assert!(link.handover_pending(now, hold));
        assert!(!link.handover_pending(now + hold, hold));
    }
}
