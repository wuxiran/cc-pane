//! 桌面 UI 提供者注册表 + 每条连接的定向可靠队列 + `uiCall` 往返（docs/123 §4.2、§4.3）。
//!
//! control 的广播通道（`WsEmitter::publish_control`）满了就丢，`uiCall` 不能走它。
//! 每条桌面 control 连接另有一条有界的 [`DirectedQueue`]：满了**立刻**以
//! `DESKTOP_BUSY` 返回给调用方，绝不静默丢消息。
//!
//! 选主（§4.3）：primary = 最近一次发 hello 的 route-B 桌面；primary 断开后按 hello
//! 时间顺延到下一个。在途调用不迁移，以 `DESKTOP_DISCONNECTED` 结束（结果未知）。

// 生产二进制里还没有 `call()` 的调用方：daemon 的 MCP `call_tool` 拦截点随 S8（宿主骨架）
// 才接上。在那之前这些项只被本模块与 control 连接的测试使用。
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, OrchestratorHostState, ToolSurface, UiBusy, UiCall,
    UiCancel, UiCancelReason, UiError, UiProviderHello, UiProviderWelcome, UiResult,
    CONTROL_PROTOCOL_VERSION,
};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

/// 每条连接的定向队列容量。`uiCall` 是人/agent 节奏的低频调用，64 条在途已经说明桌面卡住了。
pub const DIRECTED_QUEUE_CAPACITY: usize = 64;
/// daemon 在 `deadline` 之外再等多久（§4.2：「daemon 等 deadline + 2s」）。
pub const UI_RESULT_GRACE: Duration = Duration::from_secs(2);

/// 一条 control 连接的定向下行队列（发送端）。接收端由该连接的 WS 循环排空。
#[derive(Clone, Debug)]
pub struct DirectedQueue {
    tx: mpsc::Sender<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    Full,
    Closed,
}

impl DirectedQueue {
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel(capacity);
        (Self { tx }, rx)
    }

    /// 非阻塞入队。满了返回 `Full`，由调用方决定怎么报给上游——这里不丢、不等。
    pub fn try_push(&self, message: &ControlDownlink) -> Result<(), QueueError> {
        self.tx
            .try_send(message.to_json())
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => QueueError::Full,
                mpsc::error::TrySendError::Closed(_) => QueueError::Closed,
            })
    }
}

/// 一次 UI 工具转发请求。
#[derive(Debug, Clone)]
pub struct UiCallRequest {
    pub tool: String,
    pub surface: ToolSurface,
    pub args: Value,
    pub caller_launch_id: Option<String>,
    /// 桌面侧执行期限（「工具现有前端超时 + 2 秒」，由调用方按工具给）。
    pub deadline: Duration,
}

struct Provider {
    conn_id: u64,
    instance_id: String,
    hello_seq: u64,
    queue: DirectedQueue,
}

struct PendingCall {
    conn_id: u64,
    reply: oneshot::Sender<Result<String, UiError>>,
}

#[derive(Default)]
struct RegistryState {
    providers: Vec<Provider>,
    pending: HashMap<String, PendingCall>,
}

impl RegistryState {
    fn primary(&self) -> Option<&Provider> {
        self.providers.iter().max_by_key(|p| p.hello_seq)
    }

    fn provider(&self, conn_id: u64) -> Option<&Provider> {
        self.providers.iter().find(|p| p.conn_id == conn_id)
    }
}

pub struct UiProviderRegistry {
    state: Mutex<RegistryState>,
    conn_seq: AtomicU64,
    hello_seq: AtomicU64,
    call_seq: AtomicU64,
    grace: Duration,
}

impl Default for UiProviderRegistry {
    fn default() -> Self {
        Self::with_grace(UI_RESULT_GRACE)
    }
}

fn disconnected(detail: &str) -> UiError {
    UiError::new(
        codes::DESKTOP_DISCONNECTED,
        format!("desktop disconnected {detail}; the tool's effect is unknown"),
    )
}

impl UiProviderRegistry {
    pub fn with_grace(grace: Duration) -> Self {
        Self {
            state: Mutex::new(RegistryState::default()),
            conn_seq: AtomicU64::new(0),
            hello_seq: AtomicU64::new(0),
            call_seq: AtomicU64::new(0),
            grace,
        }
    }

    /// 每条 control 连接一个进程内唯一编号（与客户端自报的 instanceId 无关）。
    pub fn next_connection_id(&self) -> u64 {
        self.conn_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// 处理一次 hello：登记（或注销）并把 welcome 推进这条连接的定向队列。
    ///
    /// welcome 在锁内入队，所以它一定排在任何发往这条连接的 `uiCall` 之前。
    pub fn register(
        &self,
        conn_id: u64,
        hello: &UiProviderHello,
        queue: &DirectedQueue,
        host: &OrchestratorHostState,
    ) -> UiProviderWelcome {
        let reason = if hello.protocol == 0 {
            Some("protocol 0 is not a route-B hello".to_string())
        } else if !hello.has_capability(capabilities::UI_PROVIDER_V1) {
            Some(format!(
                "missing capability {}",
                capabilities::UI_PROVIDER_V1
            ))
        } else {
            None
        };
        let accepted = reason.is_none();

        let mut state = self.state.lock();
        if accepted {
            let hello_seq = self.hello_seq.fetch_add(1, Ordering::SeqCst) + 1;
            state.providers.retain(|p| p.conn_id != conn_id);
            state.providers.push(Provider {
                conn_id,
                instance_id: hello.instance_id.clone(),
                hello_seq,
                queue: queue.clone(),
            });
        } else {
            self.remove_provider_locked(&mut state, conn_id, "after a rejected hello");
        }
        let primary = state.primary().is_some_and(|p| p.conn_id == conn_id);
        let welcome = UiProviderWelcome {
            protocol: CONTROL_PROTOCOL_VERSION,
            accepted,
            primary,
            host: host.role,
            lease_epoch: host.epoch,
            capabilities: vec![capabilities::UI_PROVIDER_V1.to_string()],
            reason,
        };
        if let Err(error) = queue.try_push(&ControlDownlink::UiProviderWelcome(welcome.clone())) {
            warn!(conn_id, ?error, "uiProviderWelcome could not be queued");
        }
        info!(
            conn_id,
            instance_id = %hello.instance_id,
            accepted,
            primary,
            providers = state.providers.len(),
            "ui provider hello"
        );
        welcome
    }

    /// 连接断开：注销，并让绑在它上面的在途调用以 `DESKTOP_DISCONNECTED` 结束。
    pub fn unregister(&self, conn_id: u64) {
        let mut state = self.state.lock();
        self.remove_provider_locked(&mut state, conn_id, "during the call");
    }

    fn remove_provider_locked(&self, state: &mut RegistryState, conn_id: u64, detail: &str) {
        let before = state.providers.len();
        state.providers.retain(|p| p.conn_id != conn_id);
        let orphaned: Vec<String> = state
            .pending
            .iter()
            .filter(|(_, call)| call.conn_id == conn_id)
            .map(|(call_id, _)| call_id.clone())
            .collect();
        for call_id in &orphaned {
            if let Some(call) = state.pending.remove(call_id) {
                let _ = call.reply.send(Err(disconnected(detail)));
            }
        }
        if before != state.providers.len() || !orphaned.is_empty() {
            info!(
                conn_id,
                failed_calls = orphaned.len(),
                providers = state.providers.len(),
                "ui provider removed"
            );
        }
    }

    pub fn is_primary(&self, conn_id: u64) -> bool {
        self.state
            .lock()
            .primary()
            .is_some_and(|p| p.conn_id == conn_id)
    }

    /// 当前 primary 的 instanceId（诊断与测试用）。
    pub fn primary_instance(&self) -> Option<String> {
        self.state.lock().primary().map(|p| p.instance_id.clone())
    }

    pub fn provider_count(&self) -> usize {
        self.state.lock().providers.len()
    }

    pub fn pending_count(&self) -> usize {
        self.state.lock().pending.len()
    }

    /// 把一个 UI 工具调用转发给 primary 桌面并等结果。
    ///
    /// - 没有 primary → `DESKTOP_NOT_RUNNING`；
    /// - 定向队列满 → `DESKTOP_BUSY`（消息没有入队，不会晚到）；
    /// - 桌面回 `uiBusy` → `DESKTOP_NOT_READY`；
    /// - `deadline + 宽限` 内无结果 → 发 `uiCancel{timeout}`，返回 `UI_CALL_TIMEOUT`；
    /// - 调用方丢弃本 future（MCP 客户端取消）→ drop guard 发 `uiCancel{clientCancelled}`；
    /// - 连接断开 → `DESKTOP_DISCONNECTED`。不自动重试。
    pub async fn call(&self, request: UiCallRequest) -> Result<String, UiError> {
        let call_id = format!("ui-{}", self.call_seq.fetch_add(1, Ordering::Relaxed) + 1);
        let (reply_tx, reply_rx) = oneshot::channel();
        {
            let mut state = self.state.lock();
            let Some(primary) = state.primary() else {
                return Err(UiError::new(
                    codes::DESKTOP_NOT_RUNNING,
                    "no desktop UI provider is connected",
                ));
            };
            let conn_id = primary.conn_id;
            let message = ControlDownlink::UiCall(UiCall {
                call_id: call_id.clone(),
                tool: request.tool.clone(),
                surface: request.surface,
                args: request.args,
                caller_launch_id: request.caller_launch_id,
                deadline_ms: u64::try_from(request.deadline.as_millis()).unwrap_or(u64::MAX),
            });
            match primary.queue.try_push(&message) {
                Ok(()) => {}
                Err(QueueError::Full) => {
                    warn!(conn_id, tool = %request.tool, "desktop control queue full; uiCall refused");
                    return Err(UiError::new(
                        codes::DESKTOP_BUSY,
                        format!(
                            "desktop control queue is full ({DIRECTED_QUEUE_CAPACITY} messages pending)"
                        ),
                    ));
                }
                Err(QueueError::Closed) => return Err(disconnected("before the call was sent")),
            }
            state.pending.insert(
                call_id.clone(),
                PendingCall {
                    conn_id,
                    reply: reply_tx,
                },
            );
        }

        let mut guard = CancelOnDrop {
            registry: self,
            call_id: &call_id,
            armed: true,
        };
        let waited = tokio::time::timeout(request.deadline + self.grace, reply_rx).await;
        guard.armed = false;
        match waited {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(disconnected("during the call")),
            Err(_) => {
                self.cancel(&call_id, UiCancelReason::Timeout);
                Err(UiError::new(
                    codes::UI_CALL_TIMEOUT,
                    format!(
                        "desktop did not answer {} within {} ms",
                        request.tool,
                        (request.deadline + self.grace).as_millis()
                    ),
                ))
            }
        }
    }

    /// 撤销一个仍在途的调用并通知桌面。调用已经有结果时什么也不做。
    fn cancel(&self, call_id: &str, reason: UiCancelReason) {
        let mut state = self.state.lock();
        let Some(call) = state.pending.remove(call_id) else {
            return;
        };
        drop(call.reply);
        let Some(provider) = state.provider(call.conn_id) else {
            return;
        };
        let message = ControlDownlink::UiCancel(UiCancel {
            call_id: call_id.to_string(),
            reason,
        });
        if let Err(error) = provider.queue.try_push(&message) {
            // 桌面自己的 deadline 仍然兜住执行时长；这里只是少了一次提前中止。
            warn!(call_id, ?reason, ?error, "uiCancel could not be queued");
        }
    }

    /// 桌面回结果。只接受发起时那条连接的回执；迟到的（已超时 / 已取消）直接丢弃，
    /// 语义同 `deliver_frontend_reply`。返回是否命中了在途调用。
    pub fn on_result(&self, conn_id: u64, result: UiResult) -> bool {
        let call_id = result.call_id.clone();
        self.complete(conn_id, &call_id, || result.into_outcome())
    }

    /// 桌面拒绝执行 → `DESKTOP_NOT_READY`。
    pub fn on_busy(&self, conn_id: u64, busy: UiBusy) -> bool {
        let reason = busy
            .reason
            .unwrap_or_else(|| "desktop declined the call".to_string());
        self.complete(conn_id, &busy.call_id, || {
            Err(UiError::new(codes::DESKTOP_NOT_READY, reason))
        })
    }

    fn complete(
        &self,
        conn_id: u64,
        call_id: &str,
        outcome: impl FnOnce() -> Result<String, UiError>,
    ) -> bool {
        let mut state = self.state.lock();
        match state.pending.get(call_id) {
            Some(call) if call.conn_id == conn_id => {
                let call = state.pending.remove(call_id).expect("present");
                let _ = call.reply.send(outcome());
                true
            }
            Some(call) => {
                warn!(
                    call_id,
                    conn_id,
                    owner = call.conn_id,
                    "ui result from a connection that does not own the call ignored"
                );
                false
            }
            None => {
                debug!(call_id, conn_id, "late ui result dropped");
                false
            }
        }
    }
}

/// MCP 客户端取消时 rmcp 丢弃 future；这时要告诉桌面别再做了（§4.2「取消」）。
struct CancelOnDrop<'a> {
    registry: &'a UiProviderRegistry,
    call_id: &'a str,
    armed: bool,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.registry
                .cancel(self.call_id, UiCancelReason::ClientCancelled);
        }
    }
}

#[cfg(test)]
#[path = "ui_provider_tests.rs"]
mod tests;
