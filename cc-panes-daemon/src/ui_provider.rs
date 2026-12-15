//! 桌面 UI 提供者注册表 + 每条连接的定向可靠队列 + `uiCall` 往返（docs/123 §4.2、§4.3）。
//!
//! control 的广播通道（`WsEmitter::publish_control`）满了就丢，`uiCall` 不能走它。
//! 每条桌面 control 连接另有一条有界的 [`DirectedQueue`]：满了**立刻**以
//! `DESKTOP_BUSY` 返回给调用方，绝不静默丢消息。被撤销（超时 / 调用方丢弃）的调用
//! 不会再发到桌面：没写上线的由写端压下，已写上线的经优先通道发 `uiCancel`，
//! `deadlineMs` 一律是写出时的剩余预算。
//!
//! **执行握手**（`ui_call_handshake_v1`，docs/123 §4.2）：写上线的 `uiCall` 只是「请接单」。
//! 桌面回 `uiAccept`，daemon 在**同一把锁**里判断调用是否仍在途、未过期：是 → 标成执行中、
//! 回 `uiGo`（带执行预算）；否 → 回 `uiCancel`。超时判定也在这把锁里做，所以一旦向调用方报了
//! `UI_CALL_TIMEOUT`，这个调用就再也拿不到 `uiGo`，桌面也就永远不会执行它——不管 `uiCall`
//! 在传输里被耽搁了多久。放行之后的超时是 `UI_CALL_EXECUTION_TIMEOUT`（可能已执行）。
//!
//! 选主（§4.3）：primary = 最近一次发 hello 的 route-B 桌面；primary 断开后按 hello
//! 时间顺延到下一个。在途调用不迁移，以 `DESKTOP_DISCONNECTED` 结束（结果未知）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, OrchestratorHostState, ToolSurface, UiAccept, UiBusy,
    UiCall, UiCancel, UiCancelReason, UiError, UiGo, UiProviderHello, UiProviderWelcome, UiReply,
    UiResult, CONTROL_PROTOCOL_VERSION,
};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
// 统一用 tokio 的时钟：测试可以 `start_paused` 推进虚拟时间，而不是靠 sleep 赌调度。
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

/// 每条连接的定向队列容量。`uiCall` 是人/agent 节奏的低频调用，64 条排队已经说明桌面卡住了。
pub const DIRECTED_QUEUE_CAPACITY: usize = 64;
/// 每个 provider 的在途上限：未结束的调用 + 已决定发出、还没写上线的优先帧（`uiGo` /
/// `uiCancel`）。一个调用最多同时占两条优先帧（放行后又被撤销：`uiGo` + `uiCancel`），
/// 所以优先通道容量是它的两倍，`uiGo` / `uiCancel` 永远入得了队。
pub const MAX_IN_FLIGHT_PER_PROVIDER: usize = 32;
/// 放行之后，daemon 在执行预算之外再等多久结果（§4.2：「daemon 等 deadline + 2s」）。
/// 接单窗口不加宽限：窗口一过就能确定「没执行」，没有理由让调用方多等。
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
/// 两条通道：普通帧（welcome / uiCall）有界 [`DIRECTED_QUEUE_CAPACITY`]；`uiGo` /
/// `uiCancel` 走独立的优先通道（同一条 FIFO，所以同一调用的 `uiGo` 一定先于它的
/// `uiCancel`），容量是在途上限的两倍，写端总是先排空它。
#[derive(Clone, Debug)]
pub struct DirectedQueue {
    frames: mpsc::Sender<Outbound>,
    priority: mpsc::Sender<String>,
}

/// 接收端，由该连接的 WS 循环经 [`DirectedReceiver::next`] 排空。
pub struct DirectedReceiver {
    conn_id: u64,
    frames: mpsc::Receiver<Outbound>,
    priority: mpsc::Receiver<String>,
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

    /// `max_in_flight` 必须等于注册表的在途上限（测试用小值时两边一起改）；
    /// 优先通道容量取它的两倍。
    pub fn channel_with(
        conn_id: u64,
        capacity: usize,
        max_in_flight: usize,
    ) -> (Self, DirectedReceiver) {
        let (frames_tx, frames) = mpsc::channel(capacity);
        let (priority_tx, priority) = mpsc::channel(2 * max_in_flight);
        (
            Self {
                frames: frames_tx,
                priority: priority_tx,
            },
            DirectedReceiver {
                conn_id,
                frames,
                priority,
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

    fn try_push_priority(&self, message: ControlDownlink) -> Result<(), QueueError> {
        self.priority
            .try_send(message.to_json())
            .map_err(queue_error)
    }
}

impl DirectedReceiver {
    /// 下一帧要写上线的文本。优先帧（`uiGo` / `uiCancel`）先出；已取消 / 已过期的 `uiCall` 在这里被压下，
    /// 永远不会发到桌面（docs/123 §4.2「取消」）。两条通道都关了返回 `None`。
    ///
    /// 可以放进 `select!`：出队之后不再 await，被丢弃时不会吞帧。
    pub async fn next(&mut self, registry: &UiProviderRegistry) -> Option<String> {
        loop {
            let frame = tokio::select! {
                biased;
                Some(frame) = self.priority.recv() => {
                    registry.priority_written(self.conn_id);
                    return Some(frame);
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
    pub caller_bot_id: Option<String>,
    /// Local MCP request cancellation. Never serialized on the wire.
    pub cancel: Option<CancellationToken>,
    /// 「工具现有前端超时 + 2 秒」，由调用方按工具给。它同时是：
    /// - 接单窗口：从入队起算，窗口内没放行 → `UI_CALL_TIMEOUT`（确定没执行）；
    /// - 执行预算：放行时整段交给桌面（`uiGo.deadlineMs`），daemon 再加宽限等结果，
    ///   到期 → `UI_CALL_EXECUTION_TIMEOUT`（可能已执行）。
    pub deadline: Duration,
}

struct Provider {
    conn_id: u64,
    instance_id: String,
    forwarding: bool,
    host_events: bool,
    bridge: Option<cc_panes_api::control::BridgeEndpoint>,
    disconnected: CancellationToken,
    hello_seq: u64,
    queue: DirectedQueue,
}

impl Drop for Provider {
    fn drop(&mut self) {
        self.disconnected.cancel();
    }
}

struct PendingCall {
    cancel: Option<CancellationToken>,
    conn_id: u64,
    tool: String,
    /// 是否已经写上线。没写上线的调用撤销时不需要（也不该）发 `uiCancel`。
    sent: bool,
    /// 接单窗口的终点：此刻及之后到的 `uiAccept` 一律回 `uiCancel`。
    expires_at: Instant,
    /// 放行时交给桌面的执行预算。
    exec_budget: Duration,
    /// 放行（`uiGo` 已入队）之后的执行期限；`None` = 还没放行，桌面保证没在执行。
    executing_until: Option<Instant>,
    reply: oneshot::Sender<Result<UiResult, UiError>>,
}

/// [`UiProviderRegistry::on_accept`] 的处置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptOutcome {
    /// 已放行：调用标成执行中，`uiGo` 已入优先通道。
    Go,
    /// 接单窗口已过：调用就地判超时（`UI_CALL_TIMEOUT`），桌面收到 `uiCancel`。
    Refused,
    /// 没有这个在途调用（已超时 / 已撤销 / 已完成）。若它曾写上线，`uiCancel`
    /// 已经在撤销时入队，这里不重复发。
    Unknown,
    /// 不是属主连接、还没写上线、或重复的 accept：忽略。
    Ignored,
}

/// 等待中的 `round_trip()` 醒来时的判定。
enum Wake {
    /// 还没到期：睡到这个时刻再看。
    Sleep(Instant),
    /// 到期：调用已摘表（需要的 `uiCancel` 已入队），返回这个错误。
    Expired(UiError),
    /// 调用已经被别处了结（结果 / busy / 断线），结果就在 reply 通道里。
    Settled,
}

#[derive(Default)]
struct RegistryState {
    providers: Vec<Provider>,
    pending: HashMap<String, PendingCall>,
    /// 每条连接已入优先通道、还没写上线的 `uiGo` / `uiCancel` 数。按连接记（不挂在
    /// Provider 上），重发 hello 重建 Provider 时不会清零。
    unsent_priority: HashMap<u64, usize>,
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
        calls + self.unsent_priority.get(&conn_id).copied().unwrap_or(0)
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
        } else {
            [
                capabilities::UI_PROVIDER_V1,
                // 没有执行握手的桌面（S7 首版）收到 uiCall 就执行，daemon 报超时之后它仍可能
                // 执行——这里宁可不用它（调用方得到可重试的 DESKTOP_NOT_RUNNING）。
                capabilities::UI_CALL_HANDSHAKE_V1,
            ]
            .into_iter()
            .find(|capability| !hello.has_capability(capability))
            .map(|missing| format!("missing capability {missing}"))
        };
        let accepted = reason.is_none();
        let forwarding = accepted && hello.has_capability(capabilities::UI_TOOL_FORWARD_V1);
        let mut negotiated = vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
        ];
        if forwarding {
            negotiated.push(capabilities::UI_TOOL_FORWARD_V1.to_string());
        }

        let mut state = self.state.lock();
        // 被接受的 hello 拿到最大的 hello_seq，所以它就是新的 primary。
        let welcome = UiProviderWelcome {
            protocol: CONTROL_PROTOCOL_VERSION,
            accepted,
            primary: accepted,
            host: host.role,
            lease_epoch: host.epoch,
            capabilities: negotiated,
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
                forwarding,
                host_events: hello.has_capability(capabilities::HOST_EVENTS_V1),
                bridge: hello.bridge_endpoint.clone(),
                disconnected: CancellationToken::new(),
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
        state.unsent_priority.remove(&conn_id);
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

    /// Keep raw hook payloads on registered desktop queues only. Notifications
    /// go to a single primary; observations are needed by every desktop queue.
    pub(crate) fn host_event(&self, event: &str, payload: Value, primary_only: bool) -> bool {
        let frame = ControlDownlink::OrchestratorEvent(cc_panes_api::control::OrchestratorEvent {
            event: event.to_owned(),
            payload,
        });
        let state = self.state.lock();
        let deliver = |p: &Provider| p.host_events && p.queue.try_push(&frame).is_ok();
        if primary_only {
            return state.primary().is_some_and(deliver);
        }
        let mut sent = false;
        for provider in &state.providers {
            sent |= deliver(provider);
        }
        sent
    }

    /// Queue a tracked notice and return its exact recipient under the same
    /// registry lock. A later primary change must not settle the wrong batch.
    pub(crate) fn enqueue_notice(&self, frame: &ControlDownlink) -> Option<u64> {
        let state = self.state.lock();
        let provider = state.primary().filter(|provider| provider.host_events)?;
        provider.queue.try_push(frame).ok()?;
        Some(provider.conn_id)
    }

    /// Never use a secondary desktop when the primary is old or failed to bind.
    /// A stream stays on its original provider until that connection is retired.
    pub fn primary_bridge(
        &self,
    ) -> Option<(cc_panes_api::control::BridgeEndpoint, CancellationToken)> {
        let state = self.state.lock();
        let primary = state.primary()?;
        Some((primary.bridge.clone()?, primary.disconnected.clone()))
    }

    pub fn is_primary(&self, conn_id: u64) -> bool {
        self.state
            .lock()
            .primary()
            .is_some_and(|p| p.conn_id == conn_id)
    }

    /// Deliver a launch only to the primary. A full queue leaves it in the outbox.
    pub fn send_to_primary(&self, message: &ControlDownlink) -> bool {
        self.state
            .lock()
            .primary()
            .is_some_and(|p| p.queue.try_push(message).is_ok())
    }

    /// 当前 primary 的 instanceId。
    pub fn primary_instance(&self) -> Option<String> {
        self.state.lock().primary().map(|p| p.instance_id.clone())
    }

    #[cfg(test)]
    pub fn provider_count(&self) -> usize {
        self.state.lock().providers.len()
    }

    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.state.lock().pending.len()
    }

    /// S7 的握手测试入口。生产转发一律走 `forward`，不能绕过能力检查。
    #[cfg(test)]
    pub async fn call(&self, request: UiCallRequest) -> Result<String, UiError> {
        self.round_trip(request, false).await?.into_outcome()
    }

    /// 转发给协商了 ui_tool_forward_v1 的 primary，保留 MCP 工具正文、isError 和协议错误。
    pub async fn forward(&self, request: UiCallRequest) -> Result<UiReply, UiError> {
        self.round_trip(request, true)
            .await
            .map(UiResult::into_reply)
    }

    /// 把一个 UI 工具调用转发给 primary 桌面并等结果。
    ///
    /// - 没有 primary → `DESKTOP_NOT_RUNNING`；
    /// - 该 provider 在途已达上限，或定向队列满 → `DESKTOP_BUSY`（没有入队，不会晚到）；
    /// - 桌面回 `uiBusy` → `DESKTOP_NOT_READY`；
    /// - 接单窗口（`deadline`）内没放行 → 撤销，返回 `UI_CALL_TIMEOUT`（确定没执行）；
    /// - 放行后 `deadline + 宽限` 内无结果 → 撤销，返回 `UI_CALL_EXECUTION_TIMEOUT`（可能已执行）；
    /// - 调用方丢弃本 future（MCP 客户端取消）→ drop guard 撤销；
    /// - 连接断开 → `DESKTOP_DISCONNECTED`。不自动重试。
    ///
    /// 撤销：还没写上线的调用由写端直接压下；已写上线的经优先通道发 `uiCancel`。
    async fn round_trip(
        &self,
        request: UiCallRequest,
        require_forwarding: bool,
    ) -> Result<UiResult, UiError> {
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
            // 和选 primary、入队用同一把锁。旧桌面仍能走 S7，不能把转发改投给次席。
            if require_forwarding && !primary.forwarding {
                return Err(UiError::new(
                    codes::DESKTOP_NOT_READY,
                    "primary desktop did not negotiate ui_tool_forward_v1",
                ));
            }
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
            let tool = request.tool.clone();
            let call = UiCall {
                call_id: call_id.clone(),
                tool: request.tool.clone(),
                surface: request.surface,
                args: request.args,
                caller_launch_id: request.caller_launch_id,
                caller_bot_id: request.caller_bot_id,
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
                    cancel: request.cancel,
                    conn_id,
                    tool,
                    sent: false,
                    expires_at,
                    exec_budget: request.deadline,
                    executing_until: None,
                    reply: reply_tx,
                },
            );
        }

        let mut guard = CancelOnDrop {
            registry: self,
            call_id: &call_id,
            armed: true,
        };
        let mut reply_rx = reply_rx;
        let mut wake_at = expires_at;
        let outcome = loop {
            match tokio::time::timeout_at(wake_at, &mut reply_rx).await {
                Ok(Ok(outcome)) => break outcome,
                Ok(Err(_)) => break Err(disconnected("during the call")),
                // 到期与否、属于哪种超时，都在注册表锁里判定：与 `on_accept` 线性化。
                Err(_) => match self.wake(&call_id) {
                    Wake::Sleep(at) => wake_at = at,
                    Wake::Expired(error) => break Err(error),
                    Wake::Settled => {
                        break (&mut reply_rx)
                            .await
                            .unwrap_or_else(|_| Err(disconnected("during the call")))
                    }
                },
            }
        };
        guard.armed = false;
        outcome
    }

    /// `round_trip()` 的计时器到点：在锁里决定是继续等，还是撤销并报哪一种超时。
    fn wake(&self, call_id: &str) -> Wake {
        let mut state = self.state.lock();
        let Some(pending) = state.pending.get(call_id) else {
            return Wake::Settled;
        };
        let now = Instant::now();
        let error = match pending.executing_until {
            Some(until) => {
                let limit = until + self.grace;
                if now < limit {
                    return Wake::Sleep(limit);
                }
                execution_timeout(&pending.tool, pending.exec_budget + self.grace)
            }
            None => {
                if now < pending.expires_at {
                    return Wake::Sleep(pending.expires_at);
                }
                accept_timeout(&pending.tool, pending.exec_budget)
            }
        };
        self.withdraw_locked(&mut state, call_id, UiCancelReason::Timeout, None);
        Wake::Expired(error)
    }

    /// 桌面确认接单（握手第一步）。在锁里判定：调用仍在途、属于这条连接、已写上线、
    /// 接单窗口未过 → 标成执行中并回 `uiGo`；窗口已过 → 就地判超时并回 `uiCancel`。
    pub fn on_accept(&self, conn_id: u64, accept: UiAccept) -> AcceptOutcome {
        let call_id = accept.call_id;
        let mut state = self.state.lock();
        let Some(pending) = state.pending.get_mut(&call_id) else {
            debug!(%call_id, conn_id, "uiAccept for a call that is no longer in flight");
            return AcceptOutcome::Unknown;
        };
        if pending.conn_id != conn_id {
            warn!(%call_id, conn_id, owner = pending.conn_id, "uiAccept from a connection that does not own the call ignored");
            return AcceptOutcome::Ignored;
        }
        if !pending.sent || pending.executing_until.is_some() {
            warn!(%call_id, conn_id, sent = pending.sent, "unexpected uiAccept ignored");
            return AcceptOutcome::Ignored;
        }
        // The MCP handler may still be waiting to run its drop guard. Never
        // grant execution if cancellation already won the race with uiAccept.
        if pending
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            self.withdraw_locked(&mut state, &call_id, UiCancelReason::ClientCancelled, None);
            return AcceptOutcome::Refused;
        }
        let now = Instant::now();
        if now >= pending.expires_at {
            let error = accept_timeout(&pending.tool, pending.exec_budget);
            self.withdraw_locked(&mut state, &call_id, UiCancelReason::Timeout, Some(error));
            return AcceptOutcome::Refused;
        }
        let budget = pending.exec_budget;
        let go = ControlDownlink::UiGo(UiGo {
            call_id: call_id.clone(),
            deadline_ms: duration_ms(budget).max(1),
        });
        let Some(provider) = state.provider(conn_id) else {
            return AcceptOutcome::Ignored;
        };
        match provider.queue.try_push_priority(go) {
            Ok(()) => {
                *state.unsent_priority.entry(conn_id).or_default() += 1;
                if let Some(pending) = state.pending.get_mut(&call_id) {
                    pending.executing_until = Some(now + budget);
                }
                AcceptOutcome::Go
            }
            Err(error) => {
                // 优先通道容量是在途上限的两倍，入不了队说明不变式被破坏。没放行就不算执行中：
                // 调用照常在接单窗口结束时判 `UI_CALL_TIMEOUT`，桌面收到 `uiCancel`。
                warn!(%call_id, ?error, "uiGo could not be queued");
                AcceptOutcome::Ignored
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
            // 交给 `round_trip()` 的超时去收尾；它看到 `sent = false` 就不发 uiCancel。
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
        self.withdraw_locked(&mut state, call_id, reason, None);
    }

    /// 摘表；`reply` 给了就先回给调用方。已写上线的调用经优先通道发 `uiCancel`。
    fn withdraw_locked(
        &self,
        state: &mut RegistryState,
        call_id: &str,
        reason: UiCancelReason,
        reply: Option<UiError>,
    ) {
        let Some(call) = state.pending.remove(call_id) else {
            return;
        };
        match reply {
            Some(error) => {
                let _ = call.reply.send(Err(error));
            }
            None => drop(call.reply),
        }
        if !call.sent {
            return;
        }
        let Some(provider) = state.provider(call.conn_id) else {
            return;
        };
        let cancel = ControlDownlink::UiCancel(UiCancel {
            call_id: call_id.to_string(),
            reason,
        });
        match provider.queue.try_push_priority(cancel) {
            // 这条取消占着在途名额，直到写端把它写上线（`priority_written`）。
            Ok(()) => *state.unsent_priority.entry(call.conn_id).or_default() += 1,
            // 优先通道容量是在途上限的两倍，而每条优先帧都占名额，所以 Full 说明不变式被破坏。
            Err(error) => warn!(call_id, ?reason, ?error, "uiCancel could not be queued"),
        }
    }

    /// 写端写出一条 `uiGo` / `uiCancel` 后归还名额。
    fn priority_written(&self, conn_id: u64) {
        let mut state = self.state.lock();
        if let Some(count) = state.unsent_priority.get_mut(&conn_id) {
            *count = count.saturating_sub(1);
        }
    }

    /// 桌面回结果。只接受发起时那条连接的回执；迟到的（已超时 / 已取消）直接丢弃，
    /// 语义同 `deliver_frontend_reply`。返回是否命中了在途调用。
    pub fn on_result(&self, conn_id: u64, result: UiResult) -> bool {
        let call_id = result.call_id.clone();
        self.complete(conn_id, &call_id, Ok(result))
    }

    /// 桌面拒绝执行 → `DESKTOP_NOT_READY`。
    pub fn on_busy(&self, conn_id: u64, busy: UiBusy) -> bool {
        let reason = busy
            .reason
            .unwrap_or_else(|| "desktop declined the call".to_string());
        self.complete(
            conn_id,
            &busy.call_id,
            Err(UiError::new(codes::DESKTOP_NOT_READY, reason)),
        )
    }

    fn complete(&self, conn_id: u64, call_id: &str, outcome: Result<UiResult, UiError>) -> bool {
        let mut state = self.state.lock();
        match state.pending.get(call_id) {
            Some(call) if call.conn_id == conn_id => {
                let call = state.pending.remove(call_id).expect("present");
                let _ = call.reply.send(outcome);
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

fn accept_timeout(tool: &str, window: Duration) -> UiError {
    UiError::new(
        codes::UI_CALL_TIMEOUT,
        format!(
            "desktop did not accept {tool} within {} ms; it was not executed",
            window.as_millis()
        ),
    )
}

fn execution_timeout(tool: &str, waited: Duration) -> UiError {
    UiError::new(
        codes::UI_CALL_EXECUTION_TIMEOUT,
        format!(
            "desktop started {tool} but returned no result within {} ms; the tool may have executed",
            waited.as_millis()
        ),
    )
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// MCP handler 收到取消通知后丢弃转发 future，由这个 guard 负责撤销调用。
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
