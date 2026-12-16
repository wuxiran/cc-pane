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
    /// 发了 hello 但没声明 `host_coordination_v1`：它会无条件起自己的监听，按旧桌面算。
    uncoordinated: bool,
    workflow_lease: bool,
    automation_host: bool,
    task_queue_host: bool,
}

pub struct HostLink {
    pub(super) rotation: RwLock<Option<std::sync::Arc<super::routes::Rotation>>>,
    desktops: Mutex<HashMap<u64, DesktopConn>>,
    handover_requested_at: Mutex<Option<Instant>>,
    detail: RwLock<DaemonOrchestratorStatus>,
    live_gate: RwLock<std::sync::Weak<super::gate::InflightGate>>,
    changed: watch::Sender<u64>,
}

impl Default for HostLink {
    fn default() -> Self {
        Self {
            rotation: RwLock::new(None),
            live_gate: Default::default(),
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
                uncoordinated: false,
                workflow_lease: false,
                automation_host: false,
                task_queue_host: false,
            },
        );
        self.bump();
    }

    /// 桌面发来 `uiProviderHello`（不管是否被接受为 UI 提供者：发 hello 就说明认识
    /// route B）。只认已登记的桌面连接。
    /// `coordinates` = hello 声明了 `host_coordination_v1`。没声明的立即按旧桌面算
    /// （不必等 hello 超时）。
    #[cfg(test)]
    pub fn hello(&self, conn_id: u64, protocol: u32, coordinates: bool, lease: bool) {
        self.hello_with_services(conn_id, protocol, coordinates, lease, false, false);
    }

    pub fn hello_with_services(
        &self,
        conn_id: u64,
        orchestrator_protocol: u32,
        coordinates: bool,
        workflow_lease: bool,
        automation_host: bool,
        task_queue_host: bool,
    ) {
        let mut desktops = self.desktops.lock();
        let Some(conn) = desktops.get_mut(&conn_id) else {
            return;
        };
        conn.hello_protocol = Some(orchestrator_protocol);
        conn.uncoordinated = !coordinates;
        conn.workflow_lease = workflow_lease && coordinates;
        conn.automation_host = automation_host && coordinates;
        conn.task_queue_host = task_queue_host && coordinates;
        drop(desktops);
        self.bump();
    }

    /// 未发 hello 的连接同样不能假设支持租约。无桌面时允许独立驱动。
    pub fn may_drive(&self) -> bool {
        self.desktops
            .lock()
            .values()
            .all(|conn| conn.workflow_lease)
    }

    /// A pre-S14 desktop still has an independent timer. Pause even if it
    /// supports workflow leases and does not otherwise force a handover.
    pub fn may_schedule_automations(&self) -> bool {
        self.desktops
            .lock()
            .values()
            .all(|conn| conn.automation_host)
    }

    pub fn desktop_absent(&self) -> bool {
        self.desktops.lock().is_empty()
    }
    pub fn may_consume_task_queue(&self) -> bool {
        self.desktops
            .lock()
            .values()
            .all(|conn| conn.task_queue_host)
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
            if conn.uncoordinated {
                view.legacy += 1;
                continue;
            }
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

    pub(super) fn observe_gate(&self, gate: &std::sync::Arc<super::gate::InflightGate>) {
        *self.live_gate.write() = std::sync::Arc::downgrade(gate);
    }

    pub fn detail(&self) -> DaemonOrchestratorStatus {
        let mut current = self.detail.read().clone();
        // Queue scans also hold a short-lived permit. The count can change
        // between phase transitions, in particular after draining has begun.
        if let Some(gate) = self.live_gate.read().upgrade() {
            current.inflight_launches = u32::try_from(gate.inflight()).unwrap_or(u32::MAX);
        }
        current
    }

    pub fn set_detail(&self, detail: DaemonOrchestratorStatus) {
        *self.detail.write() = detail;
    }
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;

#[test]
fn offline_im_and_queue_wait_for_desktop_handoff() {
    let link = HostLink::default();
    assert!(link.desktop_absent() && link.may_consume_task_queue());
    link.connection_opened(12, true);
    assert!(!link.desktop_absent() && !link.may_consume_task_queue());
    link.hello_with_services(12, 1, true, true, true, false);
    assert!(!link.may_consume_task_queue());
    link.hello_with_services(12, 1, true, true, true, true);
    assert!(link.may_consume_task_queue() && !link.desktop_absent());
    link.connection_closed(12);
    assert!(link.desktop_absent());
}
