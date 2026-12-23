//! 终端模式与 OSC 状态信号的读线程 observer（原 output_reader 内联逻辑）。

use super::chunk_state_machine::ChunkStateMachine;
use super::host::{ObserverCtx, OutputObserver};
use super::*;

/// CSI 模式 → paste_ready：bracketed paste 开关、退出备用屏。
///
/// 必须排在 ReplayBuffer push / 发往前端之前：前端看到提示符画面时，
/// paste_ready 已经是新值。
pub(super) struct TerminalModeObserver {
    detector: csi_mode_detect::CsiModeDetector,
    paste_ready: Arc<AtomicBool>,
}

impl TerminalModeObserver {
    pub(super) fn new(paste_ready: Arc<AtomicBool>) -> Self {
        Self {
            detector: csi_mode_detect::CsiModeDetector::new(),
            paste_ready,
        }
    }
}

impl OutputObserver for TerminalModeObserver {
    fn name(&self) -> &'static str {
        "TerminalModeObserver"
    }

    fn on_chunk(&mut self, ctx: &ObserverCtx<'_>, text: &str) {
        ctx.stage("terminal-modes");
        let paste_ready = &self.paste_ready;
        self.detector
            .process(text.as_bytes(), |signal| match signal {
                csi_mode_detect::CsiModeSignal::PasteReady(ready) => {
                    paste_ready.store(ready, Ordering::Release);
                }
                csi_mode_detect::CsiModeSignal::AlternateBufferExited => {
                    paste_ready.store(false, Ordering::Release);
                }
            });
    }
}

/// daemon 下没有 orchestrator 状态机时，本地兜底状态机要用到的会话状态。
pub(super) struct OscFallbackInputs {
    pub(super) status: Arc<Mutex<SessionStatus>>,
    pub(super) hook_updated_at: Arc<Mutex<Option<Instant>>>,
    pub(super) notifier: Arc<dyn SessionNotifier>,
    /// 自报终端状态的 CLI 才把一轮的开始 / 结束转给桌面；有 hook 的走 HTTP，不重复报。
    pub(super) reports_turns: bool,
}

/// OSC 状态信号（in-band 通道）：hook 的 terminalSequence 标记、
/// shell 集成的 133 命令边界、OSC 9 通知、OSC 9;4 进度。
pub(super) struct OscStateObserver {
    detector: osc_state_detect::OscStateDetector,
    /// 与 StatusObserver 共享的本 chunk 状态机快照：这里先取，StatusObserver 复用。
    state_machine: Arc<ChunkStateMachine>,
    /// 兜底状态机首次需要时才建（等价于原来的 LazyLock）。
    fallback: Option<Arc<crate::services::SessionStateMachine>>,
    fallback_inputs: OscFallbackInputs,
    osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    status_source_store: StatusSourceStore,
}

impl OscStateObserver {
    pub(super) fn new(
        osc7501_scope: osc_state_detect::Osc7501Scope,
        state_machine: Arc<ChunkStateMachine>,
        fallback_inputs: OscFallbackInputs,
        osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
        status_source_store: StatusSourceStore,
    ) -> Self {
        Self {
            detector: osc_state_detect::OscStateDetector::new().with_osc7501_scope(osc7501_scope),
            state_machine,
            fallback: None,
            fallback_inputs,
            osc_progress_store,
            status_source_store,
        }
    }
}

impl OutputObserver for OscStateObserver {
    fn name(&self) -> &'static str {
        "OscStateObserver"
    }

    fn on_chunk(&mut self, ctx: &ObserverCtx<'_>, text: &str) {
        // 状态类信号汇入状态机（与 HTTP hook 通道在
        // on_event_with_channel 内跨通道去重）；Progress 走独立
        // 旁路存储，**不进状态机**（F5.1），所以处理不被 sm 门控——
        // OSC-only CLI（无 hook）也要能显示进度徽章。
        // A PTY can outlive many daemon host terms. Never retain a previous
        // term's listener set in the reader or waiter.
        // 本 chunk 的快照在这里取一次，后面的 StatusObserver 复用同一份（L1）。
        let state_machine = self.state_machine.begin_chunk();
        let Self {
            detector,
            fallback,
            fallback_inputs,
            osc_progress_store,
            status_source_store,
            ..
        } = self;
        let sid = ctx.session_id;
        detector.process(text.as_bytes(), |signal| {
            apply_osc_progress_signal(osc_progress_store, sid, &signal);
            let machine = match state_machine.as_ref() {
                Some(machine) => machine,
                None => fallback.get_or_insert_with(|| {
                    osc_fallback_state_machine(
                        fallback_inputs.status.clone(),
                        fallback_inputs.hook_updated_at.clone(),
                        fallback_inputs.notifier.clone(),
                        fallback_inputs.reports_turns,
                    )
                }),
            };
            apply_osc_signal(machine, sid, signal);
            // CLI 自报的状态信号与 HTTP hook 同样权威
            note_status_source(status_source_store, sid, StatusSource::Hook);
        });
    }

    fn after_send(&mut self, _ctx: &ObserverCtx<'_>) {
        // 所有 on_chunk 都已跑完：即使 StatusObserver 被禁用没取走快照，
        // 也不把状态机带到下一个 chunk。
        self.state_machine.end_chunk();
    }
}

#[cfg(test)]
#[path = "signal_observers_tests.rs"]
mod tests;
