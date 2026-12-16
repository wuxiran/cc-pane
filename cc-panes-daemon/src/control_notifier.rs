//! 把 `SessionNotifier` 的副作用转发到桌面（control 通道）。
//!
//! daemon 此前挂的是 `NoopNotifier`，导致 PTY 托管到本进程后，下面这些**不经
//! EventEmitter、走 Notifier 这条并行链**的行为在 daemon 模式下全部消失：
//! - PTY 推断出的 waiting-input（无 hook 的 CLI 只有这一条通道）
//! - 会话自然退出的系统通知
//! - last_prompt 回填与 NotificationService 清理
//! - CCChan 的 done / waiting 提醒
//!
//! 桌面侧收到后复用它自己已有的 notifier 实现，行为与本地 PTY 模式一致。

use std::sync::Arc;

use cc_panes_core::events::{EventEmitter, SessionNotifier, TurnSignal};

use crate::ws_emitter::WsEmitter;

pub struct ControlSessionNotifier {
    emitter: Arc<WsEmitter>,
}

impl ControlSessionNotifier {
    pub fn new(emitter: Arc<WsEmitter>) -> Self {
        Self { emitter }
    }
}

impl SessionNotifier for ControlSessionNotifier {
    fn notify_waiting_input(&self, session_id: &str) {
        self.emitter
            .publish_notifier_event("waitingInput", session_id, None);
    }

    fn notify_session_exited(&self, session_id: &str, exit_code: i32) {
        self.emitter
            .publish_notifier_event("sessionExited", session_id, Some(exit_code));
    }

    fn cleanup_session(&self, session_id: &str) {
        self.emitter
            .publish_notifier_event("cleanup", session_id, None);
    }

    fn notify_turn_signal(&self, session_id: &str, signal: TurnSignal) {
        self.emitter
            .publish_notifier_event(signal.name(), session_id, None);
    }
}

/// 宿主侧编排服务（`TaskBindingService`、`PipeEventService`、驱动器……）的事件出口：
/// 转成 control 下行 `orchestratorEvent`，桌面按原事件名、原 payload 转给前端
/// （docs/123 §4.4）。daemon 当宿主时由任期工具面使用（S8b-1 起）。
pub struct ControlEventEmitter {
    emitter: Arc<WsEmitter>,
}

impl ControlEventEmitter {
    pub fn new(emitter: Arc<WsEmitter>) -> Self {
        Self { emitter }
    }
}

impl EventEmitter for ControlEventEmitter {
    fn emit(&self, event: &str, payload: serde_json::Value) -> anyhow::Result<()> {
        self.emitter.publish_orchestrator_event(event, payload);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use cc_panes_api::control::{ControlDownlink, OrchestratorEvent};
    use serde_json::json;

    use super::*;

    #[test]
    fn turn_signals_reach_the_desktop_over_control() {
        let ws = Arc::new(WsEmitter::new());
        let mut control = ws.subscribe_control();
        ControlSessionNotifier::new(ws.clone()).notify_turn_signal("s-1", TurnSignal::Ended);
        let text = control.try_recv().expect("notifier on control");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["type"], "notifier");
        assert_eq!(value["sessionId"], "s-1");
        assert_eq!(
            TurnSignal::parse(value["event"].as_str().unwrap()),
            Some(TurnSignal::Ended)
        );
    }

    #[test]
    fn orchestrator_events_reach_control_subscribers_without_a_session_id() {
        let ws = Arc::new(WsEmitter::new());
        let mut control = ws.subscribe_control();
        let emitter = ControlEventEmitter::new(ws.clone());
        emitter
            .emit("workflow-changed", json!({ "id": "wf-1" }))
            .unwrap();
        let text = control.try_recv().expect("orchestratorEvent on control");
        assert_eq!(
            ControlDownlink::parse(&text).unwrap(),
            Some(ControlDownlink::OrchestratorEvent(OrchestratorEvent {
                event: "workflow-changed".to_string(),
                payload: json!({ "id": "wf-1" }),
            }))
        );
    }
}
