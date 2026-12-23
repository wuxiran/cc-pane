//! 读线程的会话状态 observer：画面推断、Codex 连续确认、无人触发忙碌门控、
//! WaitingInput 通知，以及节流的状态事件（原 output_reader 内联逻辑）。
//!
//! 分两段跑：`on_chunk`（replay push 之前）推断并写入状态；`after_send`
//! （chunk 交给合批线程之后）才发节流状态事件——与内联时代的位置一致，
//! 前端总是先收到输出、再收到由这段输出推出的状态。

use super::chunk_state_machine::ChunkStateMachine;
use super::host::{ObserverCtx, OutputObserver};
use super::*;

/// 与 TerminalService / 其他线程共享的状态与依赖。
pub(super) struct StatusObserverDeps {
    pub(super) cli_tool: CliTool,
    pub(super) pid: u32,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) notifier: Arc<dyn SessionNotifier>,
    pub(super) status: Arc<Mutex<SessionStatus>>,
    pub(super) hook_updated_at: Arc<Mutex<Option<Instant>>>,
    pub(super) last_output_at: Arc<Mutex<Instant>>,
    pub(super) output_flow: Arc<OutputFlowGate>,
    /// 与 OscStateObserver 共享的本 chunk 状态机快照（OSC 先取，这里复用并取走）。
    pub(super) state_machine: Arc<ChunkStateMachine>,
    pub(super) osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    pub(super) resource_policy_store:
        Arc<parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    pub(super) job_memory_store: Arc<parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    pub(super) status_source_store: StatusSourceStore,
    pub(super) runtime_kind: String,
    pub(super) wsl_distro: Option<String>,
}

/// `on_chunk` 推出、留给 `after_send` 发事件用的结果。
struct PendingEmit {
    status: SessionStatus,
    /// 本 chunk 的状态机快照：推断与 emit 用同一份，与内联时代一致。
    state_machine: Option<Arc<crate::services::SessionStateMachine>>,
}

pub(super) struct StatusObserver {
    deps: StatusObserverDeps,
    prev_status: SessionStatus,
    // 连续确认计数（issue #61）：Codex 强判据需连续 2 个 chunk 复现，
    // 单个 chunk 或弱提示不改变状态，也不触发 WaitingInput 通知。
    codex_waiting_strong_streak: u8,
    idle_output_streak: IdleOutputStreak,
    unsolicited_output_streak: IdleOutputStreak,
    last_emitted_status: SessionStatus,
    last_status_emit_time: Instant,
    pending: Option<PendingEmit>,
}

impl StatusObserver {
    pub(super) fn new(deps: StatusObserverDeps) -> Self {
        Self {
            deps,
            prev_status: SessionStatus::Active,
            codex_waiting_strong_streak: 0,
            idle_output_streak: IdleOutputStreak::default(),
            unsolicited_output_streak: IdleOutputStreak::default(),
            last_emitted_status: SessionStatus::Active,
            last_status_emit_time: Instant::now(),
            pending: None,
        }
    }

    /// 更新 last_output_at，返回距上一段输出的间隔（供无人触发输出的判定用）。
    fn mark_output(&self) -> Duration {
        let mut ts = self.deps.last_output_at.lock().unwrap_or_else(|e| {
            warn!("last_output_at lock poisoned, using fallback value");
            e.into_inner()
        });
        let now = Instant::now();
        let since = now.saturating_duration_since(*ts);
        *ts = now;
        since
    }

    /// 画面推断 → (门控后的推断, 原始强等待判据)。
    fn infer(&mut self, text: &str, since_prev_output: Duration) -> (SessionStatus, bool) {
        let (raw_inferred, strong_waiting) = infer_status_with_strength(text);
        let raw_strong_waiting = raw_inferred == SessionStatus::WaitingInput && strong_waiting;
        let inferred = stabilize_codex_waiting_status(
            self.deps.cli_tool,
            raw_inferred,
            raw_strong_waiting,
            &mut self.codex_waiting_strong_streak,
        );
        let inferred = gate_unsolicited_busy(
            *self.deps.status.lock().unwrap_or_else(|e| e.into_inner()),
            inferred,
            since_prev_output,
            self.deps.output_flow.input_within(UNSOLICITED_INPUT_WINDOW),
            &mut self.unsolicited_output_streak,
            Instant::now(),
        );
        (inferred, raw_strong_waiting)
    }

    /// 检测状态变更并触发通知。
    /// 阶段 2.8：hook 主导时不再由 PTY 触发 WaitingInput 通知（hook 自己上报更准）。
    /// 弱判据（`?` 结尾/裸 `>`/shell 提示符）只改徽章不弹通知：grok 这类
    /// TUI 底栏常驻 `>`，每次重绘都翻出一次伪边沿，曾造成 1-2 分钟一张的
    /// 「需要你输入」通知洪水。
    /// Codex 的连续确认已在写入状态前完成；因此通知看到的 WaitingInput
    /// 一定来自稳定强提示，而不是单个 TUI 重绘 chunk。
    fn notify_waiting_edge(&mut self, sid: &str, new_status: SessionStatus, raw_strong: bool) {
        let strong_waiting = new_status == SessionStatus::WaitingInput && raw_strong;
        if self.prev_status != SessionStatus::WaitingInput
            && new_status == SessionStatus::WaitingInput
            && strong_waiting
        {
            self.deps.notifier.notify_waiting_input(sid);
        }
        self.prev_status = new_status;
    }

    /// 发送状态事件（节流：仅在 status 变化或距上次发射 ≥2s 时发射）。
    fn emit_throttled(&mut self, sid: &str, pending: PendingEmit) {
        let now_instant = Instant::now();
        let new_status = pending.status;
        let status_changed = new_status != self.last_emitted_status;
        let time_elapsed = now_instant.duration_since(self.last_status_emit_time)
            >= std::time::Duration::from_secs(2);
        if !(status_changed || time_elapsed) {
            return;
        }
        let deps = &self.deps;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let now_ms = current_epoch_millis();
            let _ = deps.emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    sid.to_string(),
                    new_status,
                    now_ms,
                    Some(deps.pid),
                    None,
                    pending.state_machine.as_ref(),
                    Some(&deps.osc_progress_store),
                    Some(&deps.resource_policy_store),
                    Some(&deps.job_memory_store),
                    Some(deps.runtime_kind.as_str()),
                    deps.wsl_distro.as_deref(),
                    Some(&deps.status_source_store),
                ))
                .unwrap_or_default(),
            );
        }));
        self.last_emitted_status = new_status;
        self.last_status_emit_time = now_instant;
    }
}

impl OutputObserver for StatusObserver {
    fn name(&self) -> &'static str {
        "StatusObserver"
    }

    fn on_chunk(&mut self, ctx: &ObserverCtx<'_>, text: &str) {
        let sid = ctx.session_id;
        // 与 OscStateObserver 用同一份快照：两次读取之间 daemon 交接 host term
        // 也不会让同一段输出看到两台状态机（L1）。
        let state_machine = self.deps.state_machine.take_for_chunk();
        ctx.stage("status-inference");
        let since_prev_output = self.mark_output();
        let (inferred, raw_strong_waiting) = self.infer(text, since_prev_output);
        // 阶段 2.8：hook 在 30s 内活跃时，ANSI 推断仅作"无变更"兜底，
        // 不覆盖 SessionStateMachine 维护的细分 status（Thinking / ToolRunning /
        // Compacting / WaitingInput / Error / Idle）。
        let hook_active = state_machine
            .as_ref()
            .and_then(|sm| sm.seconds_since_last_hook(sid))
            .map(|secs| secs < 30)
            .unwrap_or(false);
        if release_hook_idle_on_sustained_output(
            &self.deps.status,
            &self.deps.hook_updated_at,
            &mut self.idle_output_streak,
            Instant::now(),
        ) {
            debug!(session_id = %sid, "hook idle guard released by sustained output");
        }
        let (new_status, hook_active) = update_pty_status(
            &self.deps.status,
            &self.deps.hook_updated_at,
            hook_active,
            inferred,
            Instant::now(),
        );
        if !hook_active {
            // 走了画面推断兜底：按判据强弱记来源（弱等待只该改徽章，不该拉人）
            let source = if new_status == SessionStatus::WaitingInput && !raw_strong_waiting {
                StatusSource::PtyWeak
            } else {
                StatusSource::Pty
            };
            note_status_source(&self.deps.status_source_store, sid, source);
            self.notify_waiting_edge(sid, new_status, raw_strong_waiting);
        }
        self.pending = Some(PendingEmit {
            status: new_status,
            state_machine,
        });
    }

    fn after_send(&mut self, ctx: &ObserverCtx<'_>) {
        ctx.stage("status-emit");
        if let Some(pending) = self.pending.take() {
            self.emit_throttled(ctx.session_id, pending);
        }
    }
}

#[cfg(test)]
#[path = "status_observer_tests.rs"]
mod tests;
