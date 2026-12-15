//! 在途工作的闸门（docs/123 §3.3 第 2–3 步）：交接 / 关停时先「停止接新的」，再
//! 「排空在途的」，之后才关监听、退役 manifest、释放租约。
//!
//! HTTP 请求、工作流派发和阻塞的建会话阶段都持有 [`InflightGuard`]。
//! 计数放在 `watch` 里：排空方 `wait_for(inflight == 0)`，不会丢唤醒。

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GateState {
    open: bool,
    retired: bool,
    inflight: usize,
}

#[derive(Debug)]
pub struct InflightGate {
    state: watch::Sender<GateState>,
}

/// 一件在途工作；drop 时计数减一。
#[derive(Debug)]
pub struct InflightGuard {
    gate: Arc<InflightGate>,
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.gate.state.send_modify(|state| {
            state.inflight = state.inflight.saturating_sub(1);
        });
    }
}

impl InflightGate {
    /// 新闸门是**关着**的：只有宿主任期开始时才打开。
    pub fn new() -> Arc<Self> {
        let (state, _) = watch::channel(GateState {
            open: false,
            retired: true,
            inflight: 0,
        });
        Arc::new(Self { state })
    }

    pub fn open(&self) {
        self.state.send_modify(|state| {
            state.open = true;
            state.retired = false;
        });
    }

    /// Closing the gate leaves admitted launches alone until drain finishes.
    /// After retirement even an already-running blocking launch must roll back,
    /// including while an abandoned lease is still live in SQLite.
    pub fn retire(&self) {
        self.state.send_modify(|state| {
            state.open = false;
            state.retired = true;
        });
    }

    pub fn retired(&self) -> bool {
        self.state.borrow().retired
    }

    /// 停止接新的工作；已经在途的不受影响。
    pub fn close(&self) {
        self.state.send_modify(|state| state.open = false);
    }

    pub fn is_open(&self) -> bool {
        self.state.borrow().open
    }

    pub fn inflight(&self) -> usize {
        self.state.borrow().inflight
    }

    /// 开着时登记一件在途工作；关着（交接 / 关停中）返回 `None`，调用方回
    /// `ORCHESTRATOR_HANDOVER`（可重试）。判断和计数在同一次修改里，与 [`Self::close`]
    /// 不会交错出「关了之后又进来一件」。
    pub fn enter(self: &Arc<Self>) -> Option<InflightGuard> {
        let mut admitted = false;
        self.state.send_if_modified(|state| {
            if state.open {
                state.inflight += 1;
                admitted = true;
            }
            admitted
        });
        admitted.then(|| InflightGuard { gate: self.clone() })
    }

    /// Count a step of work that an outer admission already let in (a workflow
    /// dispatch or a tool call / request holding its own guard) — the blocking
    /// session create underneath it. Closing the gate only stops *new* work, so
    /// this still admits while draining; it refuses once the term is retired, or
    /// when nothing is in flight (no outer admission can be holding the gate).
    pub fn enter_admitted(self: &Arc<Self>) -> Option<InflightGuard> {
        let mut admitted = false;
        self.state.send_if_modified(|state| {
            if state.open || (!state.retired && state.inflight > 0) {
                state.inflight += 1;
                admitted = true;
            }
            admitted
        });
        admitted.then(|| InflightGuard { gate: self.clone() })
    }

    /// 等在途工作清零，最多等 `deadline`。`true` = 排空了。调用方应先 [`Self::close`]。
    pub async fn drain(&self, deadline: Duration) -> bool {
        let mut rx = self.state.subscribe();
        let drained = tokio::time::timeout(deadline, async {
            rx.wait_for(|state| state.inflight == 0).await.is_ok()
        })
        .await;
        drained.unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn closed_gate_refuses_and_open_gate_counts() {
        let gate = InflightGate::new();
        assert!(gate.enter().is_none(), "a new gate starts closed");
        gate.open();
        let first = gate.enter().expect("open gate admits");
        let second = gate.enter().expect("open gate admits");
        assert_eq!(gate.inflight(), 2);
        gate.close();
        assert!(gate.enter().is_none(), "closing stops new work");
        assert_eq!(gate.inflight(), 2, "closing does not cancel in-flight work");
        assert!(
            !gate.retired(),
            "draining still allows admitted publication"
        );
        gate.retire();
        assert!(gate.retired());
        drop(first);
        drop(second);
        assert_eq!(gate.inflight(), 0);
    }

    #[tokio::test]
    async fn drain_waits_for_in_flight_work_and_is_bounded() {
        let gate = InflightGate::new();
        gate.open();
        let guard = gate.enter().expect("admitted");
        gate.close();
        assert!(
            !gate.drain(Duration::from_millis(50)).await,
            "drain must not report success while work is in flight"
        );
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let holder = tokio::spawn(async move {
            let _ = release_rx.await;
            drop(guard);
        });
        let draining = {
            let gate = gate.clone();
            tokio::spawn(async move { gate.drain(Duration::from_secs(5)).await })
        };
        release_tx.send(()).expect("holder alive");
        assert!(draining.await.expect("drain task"));
        holder.await.expect("holder task");
    }

    #[tokio::test]
    async fn admitted_work_continues_while_draining_until_retired() {
        let gate = InflightGate::new();
        assert!(gate.enter_admitted().is_none(), "a new gate starts closed");
        gate.open();
        let outer = gate.enter().expect("admitted");
        gate.close();
        assert!(gate.enter().is_none(), "no new work while draining");
        let inner = gate
            .enter_admitted()
            .expect("already admitted work may finish during drain");
        assert_eq!(gate.inflight(), 2, "the continuation is counted in drain");
        drop(inner);
        gate.retire();
        assert!(gate.enter_admitted().is_none(), "retired: roll back");
        drop(outer);
        gate.open();
        gate.close();
        assert!(
            gate.enter_admitted().is_none(),
            "nothing in flight: no outer admission to continue"
        );
    }

    #[tokio::test]
    async fn drain_of_an_idle_gate_returns_at_once() {
        let gate = InflightGate::new();
        assert!(gate.drain(Duration::from_millis(1)).await);
    }
}
