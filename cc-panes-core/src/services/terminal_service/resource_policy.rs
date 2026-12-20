//! 会话资源限制与内存告警。

use super::*;

impl TerminalService {
    /// 对运行中的会话重新下发资源策略（正常 / 让路 / 效率模式）。
    ///
    /// 结果写入 `resource_policy_store` 并立即推一次 TERMINAL_STATUS，前端据此显示
    /// "已降级：原因"。会话不存在 → `NotFound`（daemon 路由映射 404）。
    pub fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        let (process, status, pid, runtime_kind, wsl_distro) = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            let Some(session) = sessions.get(session_id) else {
                return Err(AppError::NotFound(format!(
                    "Session not found: {session_id}"
                )));
            };
            let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
            (
                Arc::clone(&session.process),
                status,
                session.process.pid(),
                session.runtime_kind.clone(),
                session.wsl_distro.clone(),
            )
        };
        let outcome = match process.set_resource_policy(&policy) {
            Ok(outcome) => outcome,
            Err(error) => PolicyOutcome::degraded(error.to_string()),
        };
        let mut result = ResourcePolicyStatus::from_outcome(&outcome, &policy);
        {
            let mut store = self.resource_policy_store.write();
            // 三态重下发只改 Job；Linux 侧 scope 还在，`wsl_scope` 必须保留，否则
            // 资源管理器一按"让路"WSL 会话的 cgroup 读数就消失。
            if let Some(previous) = store.get(session_id) {
                result.wsl_scope = previous.wsl_scope;
            }
            store.insert(session_id.to_string(), result.clone());
        }
        info!(
            session_id,
            outcome = ?result.outcome,
            lower_priority = policy.lower_priority,
            eco_qos = policy.eco_qos,
            "[terminal] resource policy reapplied"
        );
        if let Some(emitter) = self.emitter.read().as_ref() {
            let _ = emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    session_id.to_string(),
                    status,
                    current_epoch_millis(),
                    Some(pid),
                    None,
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(runtime_kind.as_str()),
                    wsl_distro.as_deref(),
                    Some(&self.status_source_store),
                ))
                .unwrap_or_default(),
            );
        }
        Ok(result)
    }

    /// 树内存已回落（调用方按 [`JobMemoryWarning::recovered_by`] 判定）：清掉越线条目、
    /// 重新武装通知水位、推一次 TERMINAL_STATUS 让徽标消失。返回是否确有条目被清。
    ///
    /// 会话不存在时也清条目（退出竞态），但不报错。
    pub fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        let removed = self
            .job_memory_warning_store
            .write()
            .remove(session_id)
            .is_some();
        if !removed {
            return Ok(false);
        }
        let Some((process, status, pid, runtime_kind, wsl_distro)) = ({
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            sessions.get(session_id).map(|session| {
                (
                    Arc::clone(&session.process),
                    *session.status.lock().unwrap_or_else(|e| e.into_inner()),
                    session.process.pid(),
                    session.runtime_kind.clone(),
                    session.wsl_distro.clone(),
                )
            })
        }) else {
            return Ok(true);
        };
        if let Err(error) = process.rearm_job_memory_notify() {
            warn!(session_id, %error, "[terminal] job memory notify re-arm failed");
        }
        info!(session_id, "[terminal] job memory warning cleared");
        if let Some(emitter) = self.emitter.read().as_ref() {
            let _ = emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    session_id.to_string(),
                    status,
                    current_epoch_millis(),
                    Some(pid),
                    None,
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(runtime_kind.as_str()),
                    wsl_distro.as_deref(),
                    Some(&self.status_source_store),
                ))
                .unwrap_or_default(),
            );
        }
        Ok(true)
    }

    /// 构造 Job 内存越线回调：落 `job_memory_warning_store` 并立即推一次 TERMINAL_STATUS。
    /// 在完成端口监听线程上执行，**不得**拿 `sessions` 锁之外的重锁、不得阻塞。
    pub(super) fn job_memory_notify_callback(
        &self,
        session_id: String,
        emit_ctx: Arc<std::sync::OnceLock<JobMemoryEmitContext>>,
    ) -> crate::pty::JobMemoryCallback {
        let memory_store = Arc::clone(&self.job_memory_warning_store);
        let osc_store = Arc::clone(&self.osc_progress_store);
        let policy_store = Arc::clone(&self.resource_policy_store);
        let source_store = Arc::clone(&self.status_source_store);
        let emitter = self.emitter.read().clone();
        let state_machine = self
            .state_machine
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().cloned());
        Arc::new(move |event: crate::pty::JobMemoryNotification| {
            let warning = JobMemoryWarning {
                bytes: event.bytes,
                limit_bytes: event.limit_bytes,
                at: current_epoch_millis(),
            };
            memory_store.write().insert(session_id.clone(), warning);
            warn!(
                session_id = %session_id,
                bytes = event.bytes,
                limit_bytes = event.limit_bytes,
                "[terminal] job memory notify limit exceeded (observation only, build continues)"
            );
            let (Some(emitter), Some(ctx)) = (emitter.as_ref(), emit_ctx.get()) else {
                return;
            };
            let status = *ctx.status.lock().unwrap_or_else(|e| e.into_inner());
            let _ = emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    session_id.clone(),
                    status,
                    current_epoch_millis(),
                    Some(ctx.pid),
                    None,
                    state_machine.as_ref(),
                    Some(&osc_store),
                    Some(&policy_store),
                    Some(&memory_store),
                    Some(ctx.runtime_kind.as_str()),
                    ctx.wsl_distro.as_deref(),
                    Some(&source_store),
                ))
                .unwrap_or_default(),
            );
        })
    }
}
