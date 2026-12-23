//! 输出投递出口：会话宿主（读线程 / 合批线程 / 退出线程）只认这个 trait，
//! 不再直接拼事件名和 JSON payload。
//!
//! 为什么要这层：宿主将来要挪进独立 crate（见 session-host 计划 P8/P9），
//! 它不该知道 `terminal-output` 这类前端事件名。今天唯一的实现是
//! [`EventEmitterSink`]，把调用原样翻译回旧的 `EventEmitter::emit`，
//! 事件名和 payload 与重构前逐字节一致（daemon 的 `WsEmitter` 照旧收到同样的 emit）。

use crate::constants::events as EV;
use crate::events::EventEmitter;
use crate::models::{TerminalExit, TerminalGeometry, TerminalOutput};
use std::sync::Arc;

pub(crate) trait OutputSink: Send + Sync {
    /// 投递一批输出。返回 `false` 表示字节没送达，调用方**不得**把这批计入
    /// in-flight（B-5：凭空记账会让流控闸门永久暂停生产者）。
    fn deliver(
        &self,
        session_id: &str,
        batch: &str,
        end_seq: Option<u64>,
        geometry: Option<TerminalGeometry>,
    ) -> bool;

    /// 本地流已不连续（队列满丢段 / 回执链路失效），让前端丢弃画面从快照重建。
    fn desync(&self, session_id: &str);

    /// 进程退出。`None` = 拿不到退出码（与 exit_waiter 一样按 -1 上报）。
    // exit_waiter 暂未切过来（P6 正在拆它），先留着供后续 PR 接入。
    #[allow(dead_code)]
    fn exited(&self, session_id: &str, exit_code: Option<i32>);
}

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
