//! 阶段 2 端口（docs/121 §3.3）的记录型假实现：`RecordingUi`、`RecordingNotifier`。
//! 从 `test_support.rs` 拆出；经 `test_support::*` 再导出，测试照旧 `use test_support::*`。

use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// [`RecordingUi`] 记下的一次 emit。
#[derive(Debug, Clone)]
pub(super) struct RecordedEmit {
    /// `emit_to` 的窗口标签；广播为 `None`。
    pub(super) target: Option<String>,
    pub(super) event: String,
    /// 与 Tauri 发给前端的 JSON 文本逐字节相同。
    pub(super) payload_json: String,
    /// emit 发生那一刻 pending 表里的 request_id（排序后），用来断言「先登记再发」。
    pub(super) pending_at_emit: Vec<String>,
}

impl RecordedEmit {
    pub(super) fn payload(&self) -> serde_json::Value {
        serde_json::from_str(&self.payload_json).expect("payload is json")
    }
}

/// 记录型 [`ports::OrchestratorUi`]：记下每次 emit；可配置发送失败、
/// 在 emit 内同步应答（模拟前端在 emit 返回前就回包）、或丢弃发送端。
///
/// 应答与丢弃都**只针对本次 payload 携带的关联 id**（`requestId` / `deliveryId`），
/// 与真实前端按 `request_id` 调 `respond_orchestrator_query` 一致；同时在等的其它请求不受影响。
#[derive(Default)]
pub(super) struct RecordingUi {
    pending: ports::PendingQueryMap,
    emitted: Mutex<Vec<RecordedEmit>>,
    fail_with: Mutex<Option<String>>,
    /// 只让携带这些关联 id 的 emit 失败（id → 错误文本）。
    fail_for: Mutex<HashMap<String, String>>,
    reply: Mutex<Option<String>>,
    drop_pending: AtomicBool,
    pub(super) ccchan_says: Mutex<Vec<(String, u64)>>,
}

impl RecordingUi {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// 之后的 emit 都返回 `Err(message)`（仍会被记录）。
    pub(super) fn fail_emits(&self, message: &str) {
        *self.fail_with.lock().unwrap() = Some(message.to_string());
    }

    /// 只让携带关联 id `request_id` 的 emit 返回 `Err(message)`（仍会被记录）。
    pub(super) fn fail_emits_for(&self, request_id: &str, message: &str) {
        self.fail_for
            .lock()
            .unwrap()
            .insert(request_id.to_string(), message.to_string());
    }

    /// 之后每次 emit 都用 `data` 应答本次 payload 携带的那个关联 id。
    pub(super) fn reply_with(&self, data: &str) {
        *self.reply.lock().unwrap() = Some(data.to_string());
    }

    /// 之后每次 emit 都把本次关联 id 的发送端直接丢掉（不应答）。
    pub(super) fn drop_pending_on_emit(&self) {
        self.drop_pending.store(true, Ordering::SeqCst);
    }

    pub(super) fn emitted(&self) -> Vec<RecordedEmit> {
        self.emitted.lock().unwrap().clone()
    }

    /// 模拟前端对 `request_id` 应答（走生产的 [`ports::deliver_frontend_reply`]）。
    pub(super) fn reply(&self, request_id: &str, data: &str) -> bool {
        ports::deliver_frontend_reply(&self.pending, request_id, data.to_string())
    }

    pub(super) fn pending_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.pending.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids
    }

    fn record(
        &self,
        target: Option<&str>,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        let pending_at_emit = self.pending_ids();
        self.emitted.lock().unwrap().push(RecordedEmit {
            target: target.map(str::to_string),
            event: event.to_string(),
            payload_json: payload_json.clone(),
            pending_at_emit,
        });
        let request_id = correlation_id(&payload_json);
        if let Some(message) = self.fail_with.lock().unwrap().clone() {
            return Err(message);
        }
        if let Some(message) = request_id
            .as_deref()
            .and_then(|id| self.fail_for.lock().unwrap().get(id).cloned())
        {
            return Err(message);
        }
        let Some(request_id) = request_id else {
            return Ok(());
        };
        if self.drop_pending.load(Ordering::SeqCst) {
            self.pending.lock().unwrap().remove(&request_id);
        }
        if let Some(data) = self.reply.lock().unwrap().clone() {
            ports::deliver_frontend_reply(&self.pending, &request_id, data);
        }
        Ok(())
    }
}

/// payload 顶层携带的往返关联 id：查询事件 / gh 确认框用 `requestId`，AI 面板用 `deliveryId`。
fn correlation_id(payload_json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(payload_json).ok()?;
    ["requestId", "deliveryId"]
        .iter()
        .find_map(|key| value.get(key)?.as_str().map(str::to_string))
}

impl ports::OrchestratorUi for RecordingUi {
    fn emit_json(&self, event: &str, payload_json: String) -> std::result::Result<(), String> {
        self.record(None, event, payload_json)
    }

    fn emit_json_to(
        &self,
        target: &str,
        event: &str,
        payload_json: String,
    ) -> std::result::Result<(), String> {
        self.record(Some(target), event, payload_json)
    }

    fn pending_queries(&self) -> &ports::PendingQueryMap {
        &self.pending
    }

    fn ccchan_say(&self, text: String, duration_ms: u64) -> std::result::Result<(), String> {
        self.ccchan_says.lock().unwrap().push((text, duration_ms));
        if let Some(message) = self.fail_with.lock().unwrap().clone() {
            return Err(message);
        }
        Ok(())
    }
}

/// [`RecordingNotifier`] 记下的一次调用。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum NotifierCall {
    Trigger {
        kind: String,
        source: Option<String>,
    },
    TurnEnd {
        session_id: String,
        turn_seq: u64,
        summary: Option<String>,
    },
    WaitingInput(String),
    Error {
        session_id: String,
        error_type: Option<String>,
    },
    SessionExited {
        session_id: String,
        exit_code: i32,
    },
    SlowTool {
        session_id: String,
        tool_name: String,
        tool_use_id: Option<String>,
        seconds: u64,
    },
}

/// 记录型 [`ports::OrchestratorNotifier`]；`trigger` 默认返回 sent，可配置成错误。
#[derive(Default)]
pub(super) struct RecordingNotifier {
    pub(super) calls: Mutex<Vec<NotifierCall>>,
    pub(super) trigger_error: Mutex<Option<String>>,
    /// `trigger` 收到的完整请求（`calls` 只记 kind / source）。
    pub(super) trigger_requests: Mutex<Vec<NotificationRequest>>,
}

impl ports::OrchestratorNotifier for RecordingNotifier {
    fn trigger(
        &self,
        request: NotificationRequest,
    ) -> std::result::Result<crate::services::NotificationTriggerResult, String> {
        self.trigger_requests.lock().unwrap().push(request.clone());
        self.calls.lock().unwrap().push(NotifierCall::Trigger {
            kind: request.kind,
            source: request.source,
        });
        if let Some(error) = self.trigger_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(crate::services::NotificationTriggerResult {
            sent: true,
            skipped: false,
            reason: None,
        })
    }

    fn turn_end(
        &self,
        session_id: &str,
        turn_seq: u64,
        summary: Option<&str>,
        _group_key: Option<String>,
    ) {
        self.calls.lock().unwrap().push(NotifierCall::TurnEnd {
            session_id: session_id.to_string(),
            turn_seq,
            summary: summary.map(str::to_string),
        });
    }

    fn waiting_input(&self, session_id: &str, _group_key: Option<String>) {
        self.calls
            .lock()
            .unwrap()
            .push(NotifierCall::WaitingInput(session_id.to_string()));
    }

    fn error(&self, session_id: &str, error_type: Option<&str>, _group_key: Option<String>) {
        self.calls.lock().unwrap().push(NotifierCall::Error {
            session_id: session_id.to_string(),
            error_type: error_type.map(str::to_string),
        });
    }

    fn session_exited(&self, session_id: &str, exit_code: i32, _group_key: Option<String>) {
        self.calls
            .lock()
            .unwrap()
            .push(NotifierCall::SessionExited {
                session_id: session_id.to_string(),
                exit_code,
            });
    }

    fn slow_tool(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_use_id: Option<&str>,
        seconds: u64,
        _group_key: Option<String>,
    ) {
        self.calls.lock().unwrap().push(NotifierCall::SlowTool {
            session_id: session_id.to_string(),
            tool_name: tool_name.to_string(),
            tool_use_id: tool_use_id.map(str::to_string),
            seconds,
        });
    }
}
