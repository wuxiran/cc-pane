//! Effects shared by both heavy-job hosts. The backend may change while a desktop is running.
use super::heavy_job_gate::{GateConfig, Lease};
use super::heavy_job_runtime::{HeavyJobEnvironment, FORCED_REASON, HEAVY_QUEUE_CHANGED_EVENT};
use crate::models::{ResourcePolicyStatus, SessionResourcePolicy};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;
type Backend = Arc<dyn Fn() -> Arc<dyn super::TerminalBackend> + Send + Sync>;
type Ledger =
    Arc<dyn Fn() -> Option<Arc<crate::repository::HeavyCommandsRepository>> + Send + Sync>;
/// 门禁对会话策略的**只升不降**决策（纯逻辑，便于测试）。
///
/// 审查 #1：拿槽时无脑下发 `{lower_priority:true, eco_qos:false}` 会把用户在资源管理器里
/// 选的"效率模式"关掉（`reapply_policy` 对已开过 EcoQoS 的 Job 会照 `eco_qos:false` 清掉）。
/// 所以：
/// - 拿槽：会话已经让路 / 已在效率模式 → 什么都不做；否则只加 `lower_priority`，
///   权重 / EcoQoS 保持原样，并记住拿槽前的策略；
/// - 归还：只有当前状态仍是门禁设的那样（让路且非效率模式）才还原；用户中途在
///   UI 里改过（比如切到效率模式）就不碰——那是更新的意图。
pub(crate) fn grant_policy(current: &ResourcePolicyStatus) -> Option<SessionResourcePolicy> {
    if current.lower_priority || current.eco_qos {
        return None;
    }
    Some(SessionResourcePolicy {
        lower_priority: true,
        cpu_weight: current.cpu_weight,
        eco_qos: current.eco_qos,
        memory_notify_bytes: None,
    })
}

pub(crate) fn restore_policy(
    saved: &SessionResourcePolicy,
    current: &ResourcePolicyStatus,
) -> Option<SessionResourcePolicy> {
    let still_gate_shape = current.lower_priority && !current.eco_qos;
    still_gate_shape.then_some(SessionResourcePolicy {
        lower_priority: saved.lower_priority,
        cpu_weight: current.cpu_weight,
        eco_qos: saved.eco_qos,
        memory_notify_bytes: None,
    })
}

/// Track policy baselines by session and active lease ids. App calls are serialized by PolicyQueue.
#[derive(Default)]
pub(crate) struct GateEscalations {
    saved: Mutex<HashMap<String, SessionResourcePolicy>>,
    active: Mutex<HashMap<String, HashSet<String>>>,
}

impl GateEscalations {
    fn begin(&self, session: &str, lease: &str) {
        self.active
            .lock()
            .entry(session.into())
            .or_default()
            .insert(lease.into());
    }
    fn finish(&self, session: &str, lease: &str) -> bool {
        let mut active = self.active.lock();
        if let Some(leases) = active.get_mut(session) {
            leases.remove(lease);
            if !leases.is_empty() {
                return false;
            }
        }
        active.remove(session);
        true
    }

    /// 拿槽：返回要下发的策略；`None` = 不动。`current = None`（SSH / 旧 daemon /
    /// 会话不在）也不动——看不到现状就不该改。
    pub(crate) fn plan_grant(
        &self,
        session_key: &str,
        current: Option<&ResourcePolicyStatus>,
    ) -> Option<SessionResourcePolicy> {
        let current = current?;
        let policy = grant_policy(current)?;
        self.saved.lock().insert(
            session_key.to_string(),
            SessionResourcePolicy {
                lower_priority: current.lower_priority,
                cpu_weight: current.cpu_weight,
                eco_qos: current.eco_qos,
                memory_notify_bytes: None,
            },
        );
        Some(policy)
    }

    /// 归还：门禁没改过这个会话 → `None`；改过则按 [`restore_policy`] 决定。记录一律清掉。
    pub(crate) fn plan_release(
        &self,
        session_key: &str,
        current: Option<&ResourcePolicyStatus>,
    ) -> Option<SessionResourcePolicy> {
        let saved = self.saved.lock().remove(session_key)?;
        restore_policy(&saved, current?)
    }

    #[cfg(test)]
    pub(crate) fn tracked(&self) -> usize {
        self.saved.lock().len()
    }
}

/// 真实环境：设置 → 配置；拿槽只升不降地下发 lower_priority、归还还原；归还回填台账；
/// 位次发 Tauri 事件。
pub struct AppHeavyJobEnvironment {
    settings: Arc<crate::services::SettingsService>,
    terminal_backend: Backend,
    ledger: Ledger,
    emitter: Arc<dyn crate::events::EventEmitter>,
    escalations: Arc<GateEscalations>,
    policy_queue: Arc<super::heavy_job_policy_queue::PolicyQueue>,
}

impl AppHeavyJobEnvironment {
    pub fn on_runtime(mut self, runtime: tokio::runtime::Handle) -> Self {
        self.policy_queue = Arc::new(super::heavy_job_policy_queue::PolicyQueue::on_runtime(
            runtime,
        ));
        self
    }

    pub fn new(
        settings: Arc<crate::services::SettingsService>,
        terminal_backend: Backend,
        ledger: Ledger,
        emitter: Arc<dyn crate::events::EventEmitter>,
    ) -> Self {
        Self {
            settings,
            terminal_backend,
            ledger,
            emitter,
            escalations: Arc::new(GateEscalations::default()),
            policy_queue: Arc::new(super::heavy_job_policy_queue::PolicyQueue::default()),
        }
    }
}

/// 读会话当前策略状态（daemon 后端是一次 HTTP；失败视为看不见 → `None`）。
fn current_policy_status(
    backend: &dyn crate::services::TerminalBackend,
    session_id: &str,
) -> Option<ResourcePolicyStatus> {
    match backend.get_session_status(session_id) {
        Ok(status) => status.and_then(|status| status.resource_policy),
        Err(error) => {
            debug!(session = %session_id, %error, "[heavy-gate] status lookup failed");
            None
        }
    }
}

impl HeavyJobEnvironment for AppHeavyJobEnvironment {
    fn gate_config(&self) -> GateConfig {
        let performance = self.settings.get_settings().performance;
        GateConfig {
            enabled: performance.heavy_gate_enabled,
            slots: performance
                .effective_heavy_slots(crate::models::performance_settings::logical_cores()),
            timeout: Duration::from_secs(u64::from(performance.heavy_gate_timeout_secs)),
        }
    }

    fn on_granted(&self, lease: &Lease) {
        // 让路：BELOW_NORMAL（Windows Job）/ nice，**只升不降**：会话已让路 / 已在效率模式
        // 就不碰（见 [`grant_policy`]）。daemon 后端是两次 HTTP，放 blocking 线程。
        let backend = (self.terminal_backend)();
        let escalations = Arc::clone(&self.escalations);
        let session_id = lease.session_id.clone();
        let lease_id = lease.id.clone();
        self.policy_queue.enqueue(&session_id.clone(), move || {
            escalations.begin(&session_id, &lease_id);
            let current = current_policy_status(backend.as_ref(), &session_id);
            let Some(policy) = escalations.plan_grant(&session_id, current.as_ref()) else {
                debug!(session = %session_id, ?current, "[heavy-gate] policy left as-is on grant");
                return;
            };
            match backend.set_resource_policy(&session_id, policy) {
                Ok(status) => {
                    debug!(session = %session_id, ?status, "[heavy-gate] lower_priority applied")
                }
                Err(error) => {
                    debug!(session = %session_id, %error, "[heavy-gate] set_resource_policy failed (best effort)")
                }
            }
        });
    }

    fn on_released(&self, lease: &Lease, _exit_code: Option<i32>, _duration_ms: Option<u64>) {
        // 台账行由 hook 记录器写（时长 / 退出码已在那边），这里只回填 target / 原因；
        // 并把拿槽时改过的策略还原（用户中途改过就不碰，见 [`restore_policy`]）。
        let ledger = (self.ledger)();
        let backend = (self.terminal_backend)();
        let escalations = Arc::clone(&self.escalations);
        let session_id = lease.session_id.clone();
        let lease_id = lease.id.clone();
        let cmd = lease.cmd_normalized.clone();
        let target = lease.target.as_str();
        let reason = lease.forced.then_some(FORCED_REASON);
        self.policy_queue.enqueue(&session_id.clone(), move || {
            if let Some(Err(error)) = ledger.map(|l|l.mark_target(&session_id, &cmd, target, reason)) {
                debug!(%error, "[heavy-gate] ledger mark_target failed (best effort)");
            }
            if !escalations.finish(&session_id, &lease_id) { return; }
            let current = current_policy_status(backend.as_ref(), &session_id);
            if let Some(policy) = escalations.plan_release(&session_id, current.as_ref()) {
                match backend.set_resource_policy(&session_id, policy) {
                    Ok(status) => {
                        debug!(session = %session_id, ?status, "[heavy-gate] policy restored")
                    }
                    Err(error) => {
                        debug!(session = %session_id, %error, "[heavy-gate] restore failed (best effort)")
                    }
                }
            }
        });
    }

    fn on_queue_changed(&self, session_id: &str, position: Option<(u32, u32)>) {
        let payload = match position {
            Some((position, total)) => serde_json::json!({
                "sessionId": session_id,
                "position": position,
                "total": total,
                "queued": true,
            }),
            None => serde_json::json!({
                "sessionId": session_id,
                "position": 0,
                "total": 0,
                "queued": false,
            }),
        };
        if let Err(error) = self.emitter.emit(HEAVY_QUEUE_CHANGED_EVENT, payload) {
            debug!(%error, "[heavy-gate] failed to emit heavy-queue-changed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status(lower_priority: bool, eco_qos: bool, cpu_weight: Option<u8>) -> ResourcePolicyStatus {
        ResourcePolicyStatus {
            outcome: crate::models::PolicyOutcomeKind::Applied,
            reason: None,
            lower_priority,
            eco_qos,
            cpu_weight,
            wsl_scope: false,
        }
    }

    /// 审查 #1：拿槽只升不降——已让路 / 已效率模式的会话不动；普通会话只加 lower_priority
    /// 且保留权重。
    #[test]
    fn grant_only_escalates_and_keeps_user_choices() {
        assert_eq!(
            grant_policy(&status(true, false, None)),
            None,
            "already lowered"
        );
        assert_eq!(
            grant_policy(&status(false, true, None)),
            None,
            "eco qos is above"
        );
        assert_eq!(grant_policy(&status(true, true, Some(3))), None);
        assert_eq!(
            grant_policy(&status(false, false, Some(3))),
            Some(SessionResourcePolicy {
                lower_priority: true,
                cpu_weight: Some(3),
                eco_qos: false,
                memory_notify_bytes: None,
            }),
            "normal session: lower priority, weight untouched"
        );

        let escalations = GateEscalations::default();
        assert_eq!(
            escalations.plan_grant("L1", None),
            None,
            "unknown status → hands off"
        );
        assert_eq!(escalations.tracked(), 0);
        assert!(escalations
            .plan_grant("L2", Some(&status(false, true, None)))
            .is_none());
        assert_eq!(
            escalations.tracked(),
            0,
            "nothing to restore when nothing changed"
        );
        assert!(escalations
            .plan_grant("L3", Some(&status(false, false, Some(7))))
            .is_some());
        assert_eq!(escalations.tracked(), 1);
    }

    /// 审查 #1：归还只在状态仍是门禁设的形状时还原；用户中途改过（效率模式）就不碰。
    #[test]
    fn release_restores_only_what_the_gate_changed() {
        let escalations = GateEscalations::default();
        escalations.plan_grant("L1", Some(&status(false, false, Some(7))));
        assert_eq!(
            escalations.plan_release("L1", Some(&status(true, false, Some(7)))),
            Some(SessionResourcePolicy {
                lower_priority: false,
                cpu_weight: Some(7),
                eco_qos: false,
                memory_notify_bytes: None,
            })
        );
        assert_eq!(escalations.tracked(), 0, "record consumed");
        assert_eq!(
            escalations.plan_release("L1", Some(&status(true, false, None))),
            None,
            "second release of the same lease is a no-op"
        );

        // 用户在持槽期间切到效率模式：归还不还原
        escalations.plan_grant("L2", Some(&status(false, false, None)));
        assert_eq!(
            escalations.plan_release("L2", Some(&status(true, true, None))),
            None
        );
        assert_eq!(escalations.tracked(), 0);

        // 用户在持槽期间自己把让路关了：也不碰
        escalations.plan_grant("L3", Some(&status(false, false, None)));
        assert_eq!(
            escalations.plan_release("L3", Some(&status(false, false, None))),
            None
        );

        // 归还时看不到状态（会话已退出）：不碰
        escalations.plan_grant("L4", Some(&status(false, false, None)));
        assert_eq!(escalations.plan_release("L4", None), None);

        // 没拿过的租约：不碰
        assert_eq!(
            escalations.plan_release("never", Some(&status(true, false, None))),
            None
        );
    }
    #[test]
    fn overlapping_lease_effects_restore_only_after_last_release() {
        let escalations = GateEscalations::default();
        escalations.begin("s", "old");
        escalations.begin("s", "new");
        assert!(!escalations.finish("s", "old"));
        assert!(escalations.finish("s", "new"));
        assert!(escalations.active.lock().is_empty());
    }
}
