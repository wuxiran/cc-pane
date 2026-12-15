//! Queue, long polling and resource-policy effects shared by desktop and daemon.
use super::heavy_job_gate::{
    AcquireOutcome, AcquireRequest, GateConfig, GateSnapshot, HeavyJobGate, Lease, QueuePositions,
};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tracing::{debug, info, warn};

/// 长轮询上限。ctl 客户端超时须大于它（ctl 用 35 s）。
pub const LONG_POLL_MAX: Duration = Duration::from_secs(25);
/// 无人轮询时的后台回收周期（持槽方 60 s 静默才回收，15 s 足够及时）。
const REAPER_INTERVAL: Duration = Duration::from_secs(15);
/// 发给前端的排队事件名。`queued:false` = 该会话不再排队（拿到槽 / 放弃 / 透传）。
pub const HEAVY_QUEUE_CHANGED_EVENT: &str = "heavy-queue-changed";
/// 门禁强制放行时写进台账 `offloaded_reason` 的标记。
pub const FORCED_REASON: &str = "gate-forced-timeout";

/// 门禁与外界的接缝：设置、资源策略、台账、事件。
pub trait HeavyJobEnvironment: Send + Sync {
    fn gate_config(&self) -> GateConfig;
    /// 拿到槽位（含强制放行）。实现应尽力下发 lower_priority，不得阻塞太久。
    fn on_granted(&self, lease: &Lease);
    /// 归还 / 回收。`exit_code` / `duration_ms` 只有 ctl 正常归还时才有。
    fn on_released(&self, lease: &Lease, exit_code: Option<i32>, duration_ms: Option<u64>);
    /// 某会话的排队位次变化；`None` = 不再排队。
    fn on_queue_changed(&self, session_id: &str, position: Option<(u32, u32)>);
}

pub struct HeavyJobRuntime {
    gate: Mutex<HeavyJobGate>,
    notify: Notify,
    env: Arc<dyn HeavyJobEnvironment>,
    last_positions: Mutex<QueuePositions>,
    long_poll_max: Duration,
    reaper: std::sync::Once,
}

impl HeavyJobRuntime {
    pub fn new(env: Arc<dyn HeavyJobEnvironment>, long_poll_max: Duration) -> Self {
        let gate = HeavyJobGate::new(env.gate_config());
        Self {
            gate: Mutex::new(gate),
            notify: Notify::new(),
            env,
            last_positions: Mutex::new(QueuePositions::new()),
            long_poll_max,
            reaper: std::sync::Once::new(),
        }
    }

    /// 后台回收：ctl 全被 kill 时没人再来轮询，靠它清静默租约 / 失联等待者并发事件。
    pub fn spawn_reaper(
        self: &Arc<Self>,
        spawn: impl FnOnce(std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>),
    ) {
        // The public listener and successive private bridges share one gate.
        // Use the app runtime so the reaper survives a host handover.
        self.reaper.call_once(|| {
            let state = Arc::downgrade(self);
            spawn(Box::pin(async move {
                let mut ticker = tokio::time::interval(REAPER_INTERVAL);
                loop {
                    ticker.tick().await;
                    let Some(state) = state.upgrade() else {
                        break;
                    };
                    state.reap_now();
                }
            }));
        });
    }

    fn reap_now(&self) {
        let now = Instant::now();
        let (report, changed) = {
            let mut gate = self.gate.lock();
            gate.configure(self.env.gate_config());
            let report = gate.reap(now);
            let changed = self.diff_positions(&gate);
            (report, changed)
        };
        self.publish(changed);
        if !report.dropped_leases.is_empty() || !report.dropped_waiters.is_empty() {
            self.notify.notify_waiters();
        }
        for lease in &report.dropped_leases {
            warn!(
                lease = %lease.id,
                session = %lease.session_id,
                "[heavy-gate] lease reclaimed after heartbeat silence"
            );
            self.env.on_released(lease, None, None);
        }
        for session in &report.forced {
            warn!(session = %session, "[heavy-gate] waiter timed out; forced grant");
        }
    }

    /// 一次同步的 acquire 步骤（配置重读 + reap + acquire + 事件 diff）。
    fn step_acquire(&self, now: Instant, request: AcquireRequest) -> AcquireOutcome {
        let (outcome, report, changed) = {
            let mut gate = self.gate.lock();
            gate.configure(self.env.gate_config());
            let report = gate.reap(now);
            let outcome = gate.acquire(now, request);
            let changed = self.diff_positions(&gate);
            (outcome, report, changed)
        };
        self.publish(changed);
        for lease in &report.dropped_leases {
            warn!(lease = %lease.id, "[heavy-gate] lease reclaimed after heartbeat silence");
            self.env.on_released(lease, None, None);
        }
        if !report.dropped_leases.is_empty() {
            self.notify.notify_waiters();
        }
        if let AcquireOutcome::Granted(lease) = &outcome {
            info!(
                lease = %lease.id,
                session = %lease.session_id,
                cmd = %lease.cmd_normalized,
                forced = lease.forced,
                "[heavy-gate] slot granted"
            );
            self.env.on_granted(lease);
        }
        outcome
    }

    pub fn release(
        &self,
        lease_id: &str,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
    ) -> bool {
        let now = Instant::now();
        let (released, changed) = {
            let mut gate = self.gate.lock();
            gate.configure(self.env.gate_config());
            let released = gate.release(now, lease_id);
            let changed = self.diff_positions(&gate);
            (released, changed)
        };
        self.publish(changed);
        self.notify.notify_waiters();
        match released {
            Some(lease) => {
                debug!(lease = %lease.id, session = %lease.session_id, "[heavy-gate] released");
                self.env.on_released(&lease, exit_code, duration_ms);
                true
            }
            None => false,
        }
    }

    pub fn heartbeat(&self, lease_id: &str) -> bool {
        self.gate.lock().heartbeat(Instant::now(), lease_id)
    }

    /// 持锁期间计算位次变化；发事件留到放锁后。
    fn diff_positions(&self, gate: &HeavyJobGate) -> Vec<(String, Option<(u32, u32)>)> {
        let current = gate.queue_positions();
        let mut last = self.last_positions.lock();
        let mut changed = Vec::new();
        for (session, position) in &current {
            if last.get(session) != Some(position) {
                changed.push((session.clone(), Some(*position)));
            }
        }
        for session in last.keys() {
            if !current.contains_key(session) {
                changed.push((session.clone(), None));
            }
        }
        *last = current;
        changed
    }

    fn publish(&self, changed: Vec<(String, Option<(u32, u32)>)>) {
        for (session, position) in changed {
            self.env.on_queue_changed(&session, position);
        }
    }

    pub fn snapshot(&self) -> GateSnapshot {
        self.reap_now();
        self.gate.lock().snapshot(Instant::now())
    }
    pub async fn acquire(&self, request: AcquireRequest, wait: bool) -> AcquireOutcome {
        // 已在排队的会话再来轮询（ctl 每 ≤25 s 一次）：把当前位次再发一遍当心跳。前端的
        // `queued` chip 靠它续命（60 s TTL），丢一条 `queued:false` 不会留下永远不灭的 chip。
        let refresh = self.last_positions.lock().get(&request.session_id).copied();
        if let Some(position) = refresh {
            self.env
                .on_queue_changed(&request.session_id, Some(position));
        }
        let deadline = Instant::now() + self.long_poll_max;
        loop {
            let outcome = self.step_acquire(Instant::now(), request.clone());
            let now = Instant::now();
            if !matches!(outcome, AcquireOutcome::Queued { .. }) || !wait || now >= deadline {
                return outcome;
            }
            let remaining = deadline.saturating_duration_since(now);
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = tokio::time::sleep(remaining.min(Duration::from_secs(1))) => {}
            }
        }
    }
}
/// 兜底环境：lib.rs 没来得及 manage 门禁状态时让路由仍可挂载，一律透传。
pub struct DisabledHeavyJobEnvironment;

impl HeavyJobEnvironment for DisabledHeavyJobEnvironment {
    fn gate_config(&self) -> GateConfig {
        GateConfig::disabled()
    }
    fn on_granted(&self, _lease: &Lease) {}
    fn on_released(&self, _lease: &Lease, _exit_code: Option<i32>, _duration_ms: Option<u64>) {}
    fn on_queue_changed(&self, _session_id: &str, _position: Option<(u32, u32)>) {}
}
