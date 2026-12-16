use serde_json::Value;

mod pipe_event;

pub use pipe_event::{
    PipeEvent, PipeEventKind, PipeEventPhase, ORCHESTRATION_PIPE_EVENT, PIPE_EVENT_SCHEMA_VERSION,
};

/// Framework-independent event emitter trait.
/// Tauri adapter implements this with `AppHandle.emit()`.
/// Future HTTP adapter can implement this with WebSocket broadcast.
pub trait EventEmitter: Send + Sync {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()>;
}

/// No-op emitter for testing or headless mode
pub struct NoopEmitter;

impl EventEmitter for NoopEmitter {
    fn emit(&self, _event: &str, _payload: Value) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Session notification trait (decouples from Tauri notification plugin).
/// TerminalService uses this to trigger desktop notifications.
pub trait SessionNotifier: Send + Sync {
    fn notify_waiting_input(&self, session_id: &str);
    fn notify_session_exited(&self, session_id: &str, exit_code: i32);
    fn cleanup_session(&self, session_id: &str);
    /// CLI 自报的一轮开始 / 结束 / 打断。只有本进程没有编排状态机时（桌面当宿主、PTY 在
    /// daemon）才会调用，由 daemon 转给桌面；其余实现不用管。
    fn notify_turn_signal(&self, _session_id: &str, _signal: TurnSignal) {}
}

/// 见 [`SessionNotifier::notify_turn_signal`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnSignal {
    Started,
    Ended,
    Interrupted,
}

impl TurnSignal {
    /// 跨进程的事件名（control 通道 `notifier.event`）
    pub fn name(self) -> &'static str {
        match self {
            Self::Started => "turnStarted",
            Self::Ended => "turnEnded",
            Self::Interrupted => "turnInterrupted",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        [Self::Started, Self::Ended, Self::Interrupted]
            .into_iter()
            .find(|signal| signal.name() == name)
    }
}

/// No-op notifier for testing or headless mode
pub struct NoopNotifier;

impl SessionNotifier for NoopNotifier {
    fn notify_waiting_input(&self, _session_id: &str) {}
    fn notify_session_exited(&self, _session_id: &str, _exit_code: i32) {}
    fn cleanup_session(&self, _session_id: &str) {}
}
