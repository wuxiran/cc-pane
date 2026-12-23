//! 结束会话与退出清理。

use super::*;

impl TerminalService {
    /// 关闭终端会话（来源未标注，reason 记为 Unknown）
    pub fn kill(&self, session_id: &str) -> AppResult<()> {
        self.kill_with_reason(session_id, KillReason::Unknown)
    }

    /// 关闭终端会话并标注 kill 来源，随 `session-killed` 事件广播
    pub fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        self.kill_session_reporting(session_id, reason).map(|_| ())
    }

    /// Kill and confirm the process is gone (docs/123 S4: a fenced launch may only be
    /// re-dispatched once its worker is proven dead). Same teardown as
    /// [`Self::kill_with_reason`]; then the real `process.kill()` result must be Ok
    /// and the wait thread must record an exit code within `within`. Anything less
    /// is [`KillConfirmation::Unconfirmed`]. Blocking (polls the exit code).
    pub fn kill_and_confirm(
        &self,
        session_id: &str,
        reason: KillReason,
        within: Duration,
    ) -> AppResult<crate::services::KillConfirmation> {
        use crate::services::KillConfirmation;
        let (killed, exit_code) = self.kill_session_reporting(session_id, reason)?;
        if let Err(error) = killed {
            return Ok(KillConfirmation::Unconfirmed(format!(
                "process kill failed: {error}"
            )));
        }
        let deadline = Instant::now() + within;
        loop {
            if let Some(code) = *exit_code.lock().unwrap_or_else(|error| error.into_inner()) {
                return Ok(KillConfirmation::Exited(code));
            }
            if Instant::now() >= deadline {
                return Ok(KillConfirmation::Unconfirmed(format!(
                    "no exit observed within {}ms",
                    within.as_millis()
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Kill teardown; returns the real `process.kill()` result and the session's
    /// exit-code slot (filled by the wait thread when the process is reaped).
    pub(super) fn kill_session_reporting(
        &self,
        session_id: &str,
        reason: KillReason,
    ) -> AppResult<(anyhow::Result<()>, ExitCodeSlot)> {
        info!(session_id = %session_id, reason = %reason.as_str(), "Terminal kill requested");
        // 在 sessions lock 外 drop session，避免进程终止阻塞全局会话锁
        // 两半成对移除（host → meta），之后 host-only / meta-only 读者都已查不到本会话。
        let session = {
            let mut tables = self
                .lock_session_tables()
                .map_err(|_| AppError::from("sessions lock poisoned"))?;
            tables.remove(session_id)
        }; // sessions / session_meta lock 在此释放
        crate::services::redact_gateway::RedactGateway::global().release_session(session_id);

        // 提前广播 kill 事件：`sessions.remove` 之后 `get_session_status` 已查不到本会话，
        // 若拖到 cleanup + `process.kill()`（Windows 杀进程树可达数百 ms）之后才 emit，
        // daemon 事件桥接的 500ms 状态轮询会抢先判定会话消失、只发静默 terminal-exit(-1)
        // 并退出 → socket 被 drop，队列里的 session-killed 永远读不到 → 标签关不掉。
        // 前端据 reason 决定关标签还是保留显示退出；输出已存入 dead_buffers，提前关标签不丢日志。
        if session.is_some() {
            if let Some(emitter) = self.emitter.read().as_ref() {
                let _ = emitter.emit(
                    EV::SESSION_KILLED,
                    serde_json::json!({ "sessionId": session_id, "reason": reason }),
                );
            }
        }

        if let Ok(mut input_mutexes) = self.input_mutexes.lock() {
            input_mutexes.remove(session_id);
        }
        // F5：kill 路径同步清徽章旁路条目（wait 线程只覆盖自然退出）
        self.osc_progress_store.write().remove(session_id);
        self.status_source_store.write().remove(session_id);
        self.resource_policy_store.write().remove(session_id);
        self.job_memory_warning_store.write().remove(session_id);
        wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), session_id);

        if let Some(SessionPair {
            host: session,
            meta,
        }) = session
        {
            meta.paste_ready.store(false, Ordering::Release);
            if let Ok(buffer) = session.output_buffer.lock() {
                if let Err(error) = output_archive::persist(
                    &self.app_paths,
                    session_id,
                    &buffer.get_recent(0),
                    None,
                ) {
                    warn!(session_id, %error, "failed to archive killed terminal output");
                }
            }
            // 保存 output_buffer 到 dead_buffers，供事后读取
            // 保留足够输出供用户在关闭/断连后短时间回看。
            if let Ok(mut buf) = session.output_buffer.lock() {
                buf.shrink(DEAD_OUTPUT_MAX_LINES, DEAD_OUTPUT_MAX_BYTES);
            }
            if let Ok(mut replay) = session.replay_buffer.lock() {
                replay.shrink(DEAD_REPLAY_MAX_BYTES);
            }
            if let Ok(mut dead) = self.dead_buffers.lock() {
                dead.insert(
                    session_id.to_string(),
                    DeadBufferEntry {
                        output_buffer: Arc::clone(&session.output_buffer),
                        replay_buffer: Arc::clone(&session.replay_buffer),
                        created_at: Instant::now(),
                        exit_code: Arc::clone(&session.exit_code),
                        pid: Some(session.process.pid()),
                        last_output_at: current_epoch_millis(),
                    },
                );
            }
            // 设置取消标志，通知 reader 线程停止 emit 事件
            session.cancelled.store(true, Ordering::Relaxed);
            // 拆除释放（B-1）：唤醒可能正 park 的 reader。**必须在置 cancelled 之后**
            // ——被唤醒的 reader 立刻看到取消位并退出，而不是回头再去 read() 一个
            // 正在拆的 PTY。漏掉这一步，park 中的本地 PTY 会永远卡住。
            session.output_flow.release();
            // 标记为已退出，防止等待线程在 kill 后重复发送事件
            {
                let mut s = meta.status.lock().unwrap_or_else(|e| e.into_inner());
                *s = SessionStatus::Exited;
            }
            if let Some(state_machine) = self
                .state_machine
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref()
                .cloned()
            {
                state_machine.force_exited(session_id);
            }
            let killed = session.process.kill();
            if let Err(error) = &killed {
                warn!(session_id, %error, "process kill failed");
            }
            if let Some(cleanup) = meta.managed_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            if let Some(cleanup) = meta.managed_wsl_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            // session-killed 已在 sessions.remove 后立即广播（见上），此处不再重复 emit
            // session 在此 drop，不再持有 sessions lock
            Ok((killed, Arc::clone(&session.exit_code)))
        } else {
            // fix(H2) review: kill 缺失 session 返回 typed NotFound，由命令层判定幂等成功。
            Err(AppError::NotFound(format!(
                "Session not found: {}",
                session_id
            )))
        }
    }

    /// 清理所有终端会话（应用退出时调用）
    pub fn cleanup_all(&self) {
        if let Ok(mut tables) = self.lock_session_tables() {
            let count = tables.len();
            for (
                session_id,
                SessionPair {
                    host: session,
                    meta,
                },
            ) in tables.drain()
            {
                // 先设置取消标志，通知 reader 线程停止（与 kill() 保持一致）
                session.cancelled.store(true, Ordering::Relaxed);
                // 拆除释放（B-1）：同 kill 路径——留在 park 的 reader 会拖住退出。
                session.output_flow.release();
                {
                    let mut s = meta.status.lock().unwrap_or_else(|e| e.into_inner());
                    *s = SessionStatus::Exited;
                }
                let _ = session.process.kill();
                if let Some(cleanup) = meta.managed_pi_state_cleanup.as_ref() {
                    cleanup.cleanup();
                }
                if let Some(cleanup) = meta.managed_wsl_pi_state_cleanup.as_ref() {
                    cleanup.cleanup();
                }
                wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), &session_id);
            }
            if count > 0 {
                info!("[cleanup] cleaned up {} terminal sessions", count);
            }
        }
    }
}
