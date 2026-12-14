//! 桌面 UI 提供者注册表 + 每条连接的定向可靠队列 + `uiCall` 往返（docs/123 §4.2、§4.3）。
//!
//! control 的广播通道（`WsEmitter::publish_control`）满了就丢，`uiCall` 不能走它。
//! 每条桌面 control 连接另有一条有界的 [`DirectedQueue`]：满了**立刻**以
//! `DESKTOP_BUSY` 返回给调用方，绝不静默丢消息。被撤销（超时 / 调用方丢弃）的调用
//! 不会再发到桌面：没写上线的由写端压下，已写上线的经优先通道发 `uiCancel`，
//! `deadlineMs` 一律是写出时的剩余预算。
//!
//! 选主（§4.3）：primary = 最近一次发 hello 的 route-B 桌面；primary 断开后按 hello
//! 时间顺延到下一个。在途调用不迁移，以 `DESKTOP_DISCONNECTED` 结束（结果未知）。

// 生产二进制里还没有 `call()` 的调用方：daemon 的 MCP `call_tool` 拦截点随 S8（宿主骨架）
// 才接上。在那之前这些项只被本模块与 control 连接的测试使用。
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, OrchestratorHostState, ToolSurface, UiBusy, UiCall,
    UiCancel, UiCancelReason, UiError, UiProviderHello, UiProviderWelcome, UiResult,
    CONTROL_PROTOCOL_VERSION,
};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

/// 每条连接的定向队列容量。`uiCall` 是人/agent 节奏的低频调用，64 条排队已经说明桌面卡住了。
pub const DIRECTED_QUEUE_CAPACITY: usize = 64;
/// 每个 provider 的在途上限：未结束的调用 + 已决定发出、还没写上线的 `uiCancel`。
/// 取消通道的容量就是它，所以取消永远入得了队（见 [`UiProviderRegistry::cancel`]）。
pub const MAX_IN_FLIGHT_PER_PROVIDER: usize = 32;
/// daemon 在 `deadline` 之外再等多久（§4.2：「daemon 等 deadline + 2s」）。
pub const UI_RESULT_GRACE: Duration = Duration::from_secs(2);

/// 定向队列里的一帧。`uiCall` 不在入队时序列化：写出前要先确认它还活着，并把
/// `deadlineMs` 改写成**此刻剩余**的预算——桌面收到后从零起算，不能再给它一整段。
#[derive(Debug)]
pub enum Outbound {
    Text(String),
    Call { call: UiCall, expires_at: Instant },
}

/// 一条 control 连接的定向下行队列（发送端）。
///
/// 两条通道：普通帧（welcome / uiCall）有界 [`DIRECTED_QUEUE_CAPACITY`]；`uiCancel`
/// 走独立的优先通道，容量等于在途上限，写端总是先排空它。
#[derive(Clone, Debug)]
pub struct DirectedQueue {
    frames: mpsc::Sender<Outbound>,
    cancels: mpsc::Sender<String>,
}

/// 接收端，由该连接的 WS 循环经 [`DirectedReceiver::next`] 排空。
pub struct DirectedReceiver {
    conn_id: u64,
    frames: mpsc::Receiver<Outbound>,
    cancels: mpsc::Receiver<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueError {
    Full,
    Closed,
}

fn queue_error<T>(error: mpsc::error::TrySendError<T>) -> QueueError {
    match error {
        mpsc::error::TrySendError::Full(_) => QueueError::Full,
        mpsc::error::TrySendError::Closed(_) => QueueError::Closed,
    }
}

impl DirectedQueue {
    pub fn channel(conn_id: u64, capacity: usize) -> (Self, DirectedReceiver) {
        Self::channel_with(conn_id, capacity, MAX_IN_FLIGHT_PER_PROVIDER)
    }

    /// `cancel_capacity` 必须等于注册表的在途上限（测试用小值时两边一起改）。
    pub fn channel_with(
        conn_id: u64,
        capacity: usize,
        cancel_capacity: usize,
    ) -> (Self, DirectedReceiver) {
        let (frames_tx, frames) = mpsc::channel(capacity);
        let (cancels_tx, cancels) = mpsc::channel(cancel_capacity);
        (
            Self {
                frames: frames_tx,
                cancels: cancels_tx,
            },
            DirectedReceiver {
                conn_id,
                frames,
                cancels,
            },
        )
    }

    /// 非阻塞入队。满了返回 `Full`，由调用方决定怎么报给上游——这里不丢、不等。
    pub fn try_push(&self, message: &ControlDownlink) -> Result<(), QueueError> {
        self.frames
            .try_send(Outbound::Text(message.to_json()))
            .map_err(queue_error)
    }

    fn try_push_call(&self, call: UiCall, expires_at: Instant) -> Result<(), QueueError> {
        self.frames
            .try_send(Outbound::Call { call, expires_at })
            .map_err(queue_error)
    }

    fn try_push_cancel(&self, cancel: &UiCancel) -> Result<(), QueueError> {
        self.cancels
            .try_send(ControlDownlink::UiCancel(cancel.clone()).to_json())
            .map_err(queue_error)
    }
}

impl DirectedReceiver {
    /// 下一帧要写上线的文本。取消优先；已取消 / 已过期的 `uiCall` 在这里被压下，
    /// 永远不会发到桌面（docs/123 §4.2「取消」）。两条通道都关了返回 `None`。
    ///
    /// 可以放进 `select!`：出队之后不再 await，被丢弃时不会吞帧。
    pub async fn next(&mut self, registry: &UiProviderRegistry) -> Option<String> {
        loop {
            let frame = tokio::select! {
                biased;
                Some(cancel) = self.cancels.recv() => {
                    registry.cancel_written(self.conn_id);
                    return Some(cancel);
                }
                frame = self.frames.recv() => frame?,
            };
            match frame {
                Outbound::Text(text) => return Some(text),
                Outbound::Call { call, expires_at } => {
                    if let Some(text) = registry.prepare_call(self.conn_id, call, expires_at) {
                        return Some(text);
                    }
                }
            }
        }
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
    /// 是否已经写上线。没写上线的调用撤销时不需要（也不该）发 `uiCancel`。
    sent: bool,
    reply: oneshot::Sender<Result<String, UiError>>,
}

#[derive(Default)]
struct RegistryState {
    providers: Vec<Provider>,
    pending: HashMap<String, PendingCall>,
    /// 每条连接已入取消通道、还没写上线的 `uiCancel` 数。按连接记（不挂在 Provider 上），
    /// 重发 hello 重建 Provider 时不会清零。
    unsent_cancels: HashMap<u64, usize>,
}

impl RegistryState {
    fn primary(&self) -> Option<&Provider> {
        self.providers.iter().max_by_key(|p| p.hello_seq)
    }

    fn provider(&self, conn_id: u64) -> Option<&Provider> {
        self.providers.iter().find(|p| p.conn_id == conn_id)
    }

    fn in_flight(&self, conn_id: u64) -> usize {
        let calls = self
            .pending
            .values()
            .filter(|call| call.conn_id == conn_id)
            .count();
        calls + self.unsent_cancels.get(&conn_id).copied().unwrap_or(0)
    }
}

/// [`UiProviderRegistry::register`] 失败：welcome 没能入队。调用方必须关闭这条连接。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WelcomeNotQueued(pub QueueError);

pub struct UiProviderRegistry {
    state: Mutex<RegistryState>,
    conn_seq: AtomicU64,
    hello_seq: AtomicU64,
    call_seq: AtomicU64,
    grace: Duration,
    max_in_flight: usize,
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
        Self::with_limits(grace, MAX_IN_FLIGHT_PER_PROVIDER)
    }

    pub fn with_limits(grace: Duration, max_in_flight: usize) -> Self {
        Self {
            state: Mutex::new(RegistryState::default()),
            conn_seq: AtomicU64::new(0),
            hello_seq: AtomicU64::new(0),
            call_seq: AtomicU64::new(0),
            grace,
            max_in_flight,
        }
    }

    /// 每条 control 连接一个进程内唯一编号（与客户端自报的 instanceId 无关）。
    pub fn next_connection_id(&self) -> u64 {
        self.conn_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// 处理一次 hello：先把 welcome 推进这条连接的定向队列，入队成功才登记（或注销）。
    ///
    /// - welcome 在锁内、登记之前入队，所以它一定排在发往这条连接的任何 `uiCall` 之前；
    /// - 入不了队（队列满 / 已关）→ 这次 hello 不生效，该连接原有的登记也撤掉
    ///   （primary 回到别的连接，它的在途调用 `DESKTOP_DISCONNECTED`），返回
    ///   [`WelcomeNotQueued`]，调用方关闭连接，让桌面重连后重新 hello。
    pub fn register(
        &self,
        conn_id: u64,
        hello: &UiProviderHello,
        queue: &DirectedQueue,
        host: &OrchestratorHostState,
    ) -> Result<UiProviderWelcome, WelcomeNotQueued> {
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
        // 被接受的 hello 拿到最大的 hello_seq，所以它就是新的 primary。
        let welcome = UiProviderWelcome {
            protocol: CONTROL_PROTOCOL_VERSION,
            accepted,
            primary: accepted,
            host: host.role,
            lease_epoch: host.epoch,
            capabilities: vec![capabilities::UI_PROVIDER_V1.to_string()],
            reason,
        };
        if let Err(error) = queue.try_push(&ControlDownlink::UiProviderWelcome(welcome.clone())) {
            warn!(
                conn_id,
                ?error,
                "uiProviderWelcome could not be queued; dropping the registration"
            );
            self.remove_provider_locked(&mut state, conn_id, "after a failed re-registration");
            return Err(WelcomeNotQueued(error));
        }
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
        info!(
            conn_id,
            instance_id = %hello.instance_id,
            accepted,
            providers = state.providers.len(),
            "ui provider hello"
        );
        Ok(welcome)
    }

    /// 连接断开：注销，并让绑在它上面的在途调用以 `DESKTOP_DISCONNECTED` 结束。
    pub fn unregister(&self, conn_id: u64) {
        let mut state = self.state.lock();
        self.remove_provider_locked(&mut state, conn_id, "during the call");
        state.unsent_cancels.remove(&conn_id);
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
    /// - 该 provider 在途已达上限，或定向队列满 → `DESKTOP_BUSY`（没有入队，不会晚到）；
    /// - 桌面回 `uiBusy` → `DESKTOP_NOT_READY`；
    /// - `deadline + 宽限` 内无结果 → 撤销，返回 `UI_CALL_TIMEOUT`；
    /// - 调用方丢弃本 future（MCP 客户端取消）→ drop guard 撤销；
    /// - 连接断开 → `DESKTOP_DISCONNECTED`。不自动重试。
    ///
    /// 撤销：还没写上线的调用由写端直接压下；已写上线的经优先通道发 `uiCancel`。
    pub async fn call(&self, request: UiCallRequest) -> Result<String, UiError> {
        let call_id = format!("ui-{}", self.call_seq.fetch_add(1, Ordering::Relaxed) + 1);
        let (reply_tx, reply_rx) = oneshot::channel();
        let expires_at = Instant::now() + request.deadline;
        {
            let mut state = self.state.lock();
            let Some(primary) = state.primary() else {
                return Err(UiError::new(
                    codes::DESKTOP_NOT_RUNNING,
                    "no desktop UI provider is connected",
                ));
            };
            let conn_id = primary.conn_id;
            let in_flight = state.in_flight(conn_id);
            if in_flight >= self.max_in_flight {
                warn!(conn_id, in_flight, tool = %request.tool, "desktop in-flight limit reached; uiCall refused");
                return Err(UiError::new(
                    codes::DESKTOP_BUSY,
                    format!(
                        "desktop already has {in_flight} UI calls in flight (limit {})",
                        self.max_in_flight
                    ),
                ));
            }
            let primary = state.provider(conn_id).expect("primary present");
            let call = UiCall {
                call_id: call_id.clone(),
                tool: request.tool.clone(),
                surface: request.surface,
                args: request.args,
                caller_launch_id: request.caller_launch_id,
                // 写出时按剩余预算改写（`prepare_call`）。
                deadline_ms: duration_ms(request.deadline),
            };
            match primary.queue.try_push_call(call, expires_at) {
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
                    sent: false,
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

    /// 写端出队一条 `uiCall` 时调用：调用已撤销或已过期就压下（返回 `None`），
    /// 否则标记为已发出，并把 `deadlineMs` 改写成此刻的剩余预算。
    fn prepare_call(&self, conn_id: u64, mut call: UiCall, expires_at: Instant) -> Option<String> {
        let mut state = self.state.lock();
        let Some(pending) = state.pending.get_mut(&call.call_id) else {
            debug!(call_id = %call.call_id, "uiCall withdrawn before transmission; suppressed");
            return None;
        };
        if pending.conn_id != conn_id {
            warn!(call_id = %call.call_id, conn_id, "uiCall queued on a foreign connection; suppressed");
            return None;
        }
        let remaining = expires_at.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            // 交给 `call()` 的超时去收尾；它看到 `sent = false` 就不发 uiCancel。
            debug!(call_id = %call.call_id, "uiCall expired in the queue; suppressed");
            return None;
        }
        pending.sent = true;
        call.deadline_ms = duration_ms(remaining).max(1);
        Some(ControlDownlink::UiCall(call).to_json())
    }

    /// 撤销一个仍在途的调用。没写上线的由写端压下；已写上线的经优先通道发 `uiCancel`。
    /// 调用已经有结果时什么也不做。
    fn cancel(&self, call_id: &str, reason: UiCancelReason) {
        let mut state = self.state.lock();
        let Some(call) = state.pending.remove(call_id) else {
            return;
        };
        drop(call.reply);
        if !call.sent {
            return;
        }
        let Some(provider) = state.provider(call.conn_id) else {
            return;
        };
        let cancel = UiCancel {
            call_id: call_id.to_string(),
            reason,
        };
        match provider.queue.try_push_cancel(&cancel) {
            // 这条取消占着在途名额，直到写端把它写上线（`cancel_written`）。
            Ok(()) => *state.unsent_cancels.entry(call.conn_id).or_default() += 1,
            // 取消通道容量 = 在途上限，而每条取消都占名额，所以 Full 说明不变式被破坏。
            Err(error) => warn!(call_id, ?reason, ?error, "uiCancel could not be queued"),
        }
    }

    /// 写端写出一条 `uiCancel` 后归还名额。
    fn cancel_written(&self, conn_id: u64) {
        let mut state = self.state.lock();
        if let Some(count) = state.unsent_cancels.get_mut(&conn_id) {
            *count = count.saturating_sub(1);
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

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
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
