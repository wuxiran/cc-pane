//! [`OutputSink`]（宿主接口，见 `host::output_sink`）的 core 实现：把宿主的投递调用
//! 原样翻译回旧的 `EventEmitter::emit`，事件名和 payload 与重构前逐字节一致
//! （daemon 的 `WsEmitter` 照旧收到同样的 emit）。它依赖 core 的事件名与 emitter，
//! 所以留在宿主之外。

use crate::constants::events as EV;
use crate::events::EventEmitter;
use crate::models::{TerminalExit, TerminalGeometry, TerminalOutput};
use std::sync::Arc;

use super::host::OutputSink;

/// 把 [`OutputSink`] 调用翻译成既有的 `EventEmitter` 事件。
pub(crate) struct EventEmitterSink {
    emitter: Arc<dyn EventEmitter>,
}

impl EventEmitterSink {
    pub(crate) fn new(emitter: Arc<dyn EventEmitter>) -> Self {
        Self { emitter }
    }
}

impl OutputSink for EventEmitterSink {
    fn deliver(
        &self,
        session_id: &str,
        batch: &str,
        end_seq: Option<u64>,
        geometry: Option<TerminalGeometry>,
    ) -> bool {
        self.emitter
            .emit(
                EV::TERMINAL_OUTPUT,
                serde_json::to_value(&TerminalOutput {
                    session_id: session_id.to_string(),
                    data: batch.to_string(),
                    end_seq,
                    geometry,
                })
                .unwrap_or_default(),
            )
            .is_ok()
    }

    fn desync(&self, session_id: &str) {
        let _ = self.emitter.emit(
            EV::TERMINAL_DESYNC,
            serde_json::json!({ "sessionId": session_id }),
        );
    }

    fn exited(&self, session_id: &str, exit_code: Option<i32>) {
        let _ = self.emitter.emit(
            EV::TERMINAL_EXIT,
            serde_json::to_value(&TerminalExit {
                session_id: session_id.to_string(),
                exit_code: exit_code.unwrap_or(-1),
            })
            .unwrap_or_default(),
        );
    }
}

#[cfg(test)]
#[path = "output_sink_tests.rs"]
mod tests;
