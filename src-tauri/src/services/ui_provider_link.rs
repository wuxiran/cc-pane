//! 桌面作为 UI 提供者（docs/123 §4）：control 协议 v1 的桌面侧状态机。
//!
//! 这里不碰 tauri：I/O（WS 收发、`app.emit`、拉快照）留在
//! `terminal_daemon_control_link`，本模块只把下行消息变成「要做的事」，并在
//! tokio 任务里执行 `uiCall`、把结果写进出站队列。
//!
//! **开关**：只有 `orchestrator.host != "desktop"` 时桌面才发 hello、才处理本协议的
//! 下行；默认 `desktop` 下行为与旧桌面完全一样（本协议消息一律忽略）。
//!
//! **工具分发**：经 [`UiToolDispatcher`] 端口接入。默认的 [`UnwiredUiToolDispatcher`] 对每个
//! 调用回 `uiBusy`，daemon 侧得到 `DESKTOP_NOT_READY`（可重试），不会假装执行成功。
//! S8b-3a 起，`orchestrator.host != desktop` 时组合根装上真实分发
//! （`orchestrator_service::ForwardedToolDispatcher`：「桌面执行」的 39 个工具在本地执行，
//! 结果与本地调用逐字相同）。真实分发只在 welcome 也声明了 `ui_tool_forward_v1` 时才用；
//! 没声明（S7 的 daemon）时照旧当 [`UnwiredUiToolDispatcher`]，行为与 S7 相同。
//!
//! **执行握手**（`ui_call_handshake_v1`，docs/123 §4.2）：`uiCall` 只是「请接单」。桌面回
//! `uiAccept`，**收到 `uiGo` 才执行**；收到 `uiCancel`（daemon 已判超时 / 已撤销）就永不执行。
//! daemon 的 welcome 没声明握手（旧 daemon）时，每个 `uiCall` 立刻回 `uiBusy`，既不执行
//! 也不等 `uiGo`。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, ControlUplink, LaunchAck, OrchestratorSnapshot, UiAccept,
    UiBusy, UiCall, UiError, UiGo, UiProviderHello, UiProviderWelcome, UiResult,
    CONTROL_PROTOCOL_VERSION, ORCHESTRATOR_PROTOCOL_VERSION,
};
use cc_panes_core::models::settings::OrchestratorSettings;
use futures_util::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tracing::{debug, warn};

/// 前端事件名。与 `orchestrator_service::ports::events::LAUNCH_TASK` 相同（测试锁住），
/// 这里不直接引用，免得和 S6 的搬迁互相牵连。
pub(crate) const LAUNCH_TASK_EVENT: &str = "orchestrator-launch-task";
pub(crate) const WORKFLOW_CHANGED_EVENT: &str =
    cc_panes_core::services::workflow_driver::WORKFLOW_CHANGED_EVENT;

/// 允许经 `orchestratorEvent` 转发成本地事件的名字（docs/123 §4.4）。别的一律留痕丢弃：
/// daemon 不能借这条通道冒充任意前端事件（比如往返查询、确认框）。
pub(crate) const FORWARDED_EVENTS: &[&str] = &[
    WORKFLOW_CHANGED_EVENT,
    cc_panes_core::services::heavy_job_runtime::HEAVY_QUEUE_CHANGED_EVENT,
    cc_panes_core::services::automation_service::AUTOMATIONS_CHANGED_EVENT,
    LAUNCH_TASK_EVENT,
    cc_panes_core::services::bot_service::BOTS_CHANGED_EVENT,
    "task-binding-changed",
    "task-queue-updated",
    cc_panes_core::events::ORCHESTRATION_PIPE_EVENT,
    "history-updated",
    "plan-recorded",
];

/// 已结束（完成 / 取消）的 callId 记多少个，用来认出迟到的重复 `uiCall`。
/// 先进先出淘汰（不是 LRU）。callId 在一条连接内唯一（daemon 进程内单调 `ui-N`，
/// 不重试；daemon 重启必然断线，桌面换新会话、新表），所以这张表只是纵深防御：
/// 真正挡住重放执行的是握手——被淘汰的旧 id 即使再来一次，daemon 也没有对应的在途调用，
/// 不会回 `uiGo`。
pub(crate) const FINISHED_CALL_HISTORY: usize = 1024;

/// 回了 `uiAccept` 之后最多等 `uiGo` 多久：`uiCall.deadlineMs`（接单窗口）再加这么多。
/// daemon 只在窗口内放行，超过窗口才到的 `uiGo` 只可能是传输耽搁；等到这里就不再等，
/// 只为让表有界（daemon 之后报的是「可能已执行」，偏保守但正确）。
pub(crate) const GO_WAIT_SLACK: Duration = Duration::from_secs(2);

/// 出站（桌面 → daemon）协议帧的队列容量。daemon 侧每条连接最多 64 个在途调用，
/// 结果帧一个调用一条，所以这里装得下全部在途结果。
pub(crate) const OUTBOUND_CAPACITY: usize = 128;

/// 设置里的开关（docs/123 §8 S7 / S8）。默认 `desktop`：桌面自己当宿主，不注册 UI 提供者。
pub(crate) fn ui_provider_enabled(settings: &OrchestratorSettings) -> bool {
    !settings.desktop_is_host()
}

/// [`ui_provider_enabled`] 的纯函数版本（环境变量值由调用方给）。
#[cfg(test)]
pub(crate) fn ui_provider_enabled_with_env(
    settings: &OrchestratorSettings,
    env: Option<&str>,
) -> bool {
    settings.host_mode_with_env(env)
        != cc_panes_core::models::orchestrator_settings::OrchestratorHostMode::Desktop
}

/// S10：桌面支持受租约约束的唯一写者，宿主可按能力决定是否驱动工作流。
pub(crate) fn hello(instance_id: &str) -> UiProviderHello {
    UiProviderHello {
        protocol: CONTROL_PROTOCOL_VERSION,
        instance_id: instance_id.to_string(),
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::ORCHESTRATOR_EVENT_V1.to_string(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
            capabilities::HOST_COORDINATION_V1.to_string(),
            capabilities::WORKFLOW_LEASE_V1.to_string(),
            capabilities::AUTOMATION_HOST_V1.to_string(),
            capabilities::TASK_QUEUE_HOST_V1.to_string(),
            capabilities::UI_TOOL_FORWARD_V1.to_string(),
            capabilities::HOST_EVENTS_V1.to_string(),
        ],
        orchestrator_protocol: ORCHESTRATOR_PROTOCOL_VERSION,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        bridge_endpoint: None,
    }
}

/// 前端建好标签后回执（§6.3）。
pub(crate) fn launch_ack_message(session_id: &str, tab_id: Option<&str>) -> String {
    ControlUplink::LaunchAck(LaunchAck {
        session_id: session_id.to_string(),
        tab_id: tab_id.map(str::to_string),
    })
    .to_json()
}

/// 一次 UI 工具执行的结果。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UiDispatchOutcome {
    /// 工具原始返回字符串，原样回传。
    Text(String),
    /// 工具执行了、按 MCP 语义回了 `isError`：原始正文，原样回传（`uiResult.isError`）。
    ToolError(String),
    /// 工具执行了但报错。
    Failed(UiError),
    /// 桌面现在不能执行（前端未就绪等）→ `uiBusy`。
    NotReady(String),
}

/// 把 `uiCall` 交给桌面已有的 UI 工具实现。
pub(crate) trait UiToolDispatcher: Send + Sync {
    fn dispatch(&self, call: UiCall) -> BoxFuture<'static, UiDispatchOutcome>;
}

/// 真实分发接上之前的默认实现：一律「未就绪」。
pub(crate) struct UnwiredUiToolDispatcher;

impl UiToolDispatcher for UnwiredUiToolDispatcher {
    fn dispatch(&self, call: UiCall) -> BoxFuture<'static, UiDispatchOutcome> {
        Box::pin(async move {
            UiDispatchOutcome::NotReady(format!(
                "UI tool dispatch is not wired in this build ({})",
                call.tool
            ))
        })
    }
}

/// control WS 可能在 setup 装好分发器之前就连上。会话共享这个槽，收到 uiGo
/// 才取实现，避免让早连上的会话一直回 uiBusy。安装前的调用不排队、不重放。
#[derive(Default)]
pub(crate) struct UiToolDispatcherSlot(OnceLock<Arc<dyn UiToolDispatcher>>);

impl UiToolDispatcherSlot {
    pub(crate) fn session(self: &Arc<Self>, outbound: mpsc::Sender<String>) -> UiProviderSession {
        UiProviderSession::new(self.clone(), outbound)
    }

    pub(crate) fn install(&self, dispatcher: Arc<dyn UiToolDispatcher>) {
        if self.0.set(dispatcher).is_err() {
            warn!("UI tool dispatcher already installed on this control link");
        }
    }
}

impl UiToolDispatcher for UiToolDispatcherSlot {
    fn dispatch(&self, call: UiCall) -> BoxFuture<'static, UiDispatchOutcome> {
        match self.0.get() {
            Some(dispatcher) => dispatcher.dispatch(call),
            None => UnwiredUiToolDispatcher.dispatch(call),
        }
    }
}

/// 交给 I/O 层去做的事。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ProviderAction {
    Hook(Value),
    Notice(Value),
    /// 以原事件名、原 payload 发本地事件（受 WebView 门禁约束）。
    Emit {
        event: String,
        payload: Value,
    },
    /// welcome 之后拉一次 `/api/orchestrator/snapshot`（§4.5）。拉回来的结果只有在
    /// 票据仍是最新的时候才能补播（[`SnapshotTicket::apply_if_current`]）。
    PullSnapshot(SnapshotTicket),
}

/// 快照补播的围栏。每次拉快照领一张新票，会话结束（断线）时作废全部票：
/// 晚回来的旧快照（比新快照后完成、或属于已断开的连接）一律不补播。
#[derive(Debug, Default)]
pub(crate) struct SnapshotFence {
    latest: Mutex<u64>,
}

impl SnapshotFence {
    fn issue(self: &Arc<Self>) -> SnapshotTicket {
        let mut latest = self.latest.lock();
        *latest += 1;
        SnapshotTicket {
            fence: self.clone(),
            ticket: *latest,
        }
    }

    fn invalidate(&self) {
        *self.latest.lock() += 1;
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SnapshotTicket {
    fence: Arc<SnapshotFence>,
    ticket: u64,
}

impl PartialEq for SnapshotTicket {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.fence, &other.fence) && self.ticket == other.ticket
    }
}

impl SnapshotTicket {
    /// 票据仍是最新的才执行 `apply`（在围栏锁内执行，补播与作废不会交错）。返回是否执行了。
    pub(crate) fn apply_if_current(&self, apply: impl FnOnce()) -> bool {
        let latest = self.fence.latest.lock();
        if *latest != self.ticket {
            debug!(
                ticket = self.ticket,
                latest = *latest,
                "stale orchestrator snapshot dropped"
            );
            return false;
        }
        apply();
        true
    }
}

/// 快照 → 本地事件：
/// - 每份快照**恰好一次** `workflow-changed`（哪怕一个工作流都没有）：前端收到就整表重查，
///   断线期间被删掉的工作流也能对齐。payload 的 `id` 为 null，`source` 标明来自快照；
/// - 每个待播报启动一次 `orchestrator-launch-task`（前端按 `sessionId` 去重），
///   payload 加 `replayed: true`：补播的启动只落位，不抢焦点、不切布局。
pub(crate) fn snapshot_actions(snapshot: &OrchestratorSnapshot) -> Vec<ProviderAction> {
    let reconcile = ProviderAction::Emit {
        event: WORKFLOW_CHANGED_EVENT.to_string(),
        payload: json!({
            "id": null,
            "source": "snapshot",
            "workflowIds": snapshot.workflows.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(),
        }),
    };
    let launches = snapshot.pending_launches.iter().map(|launch| {
        let mut payload = launch.payload.clone();
        if let Some(object) = payload.as_object_mut() {
            object.insert("replayed".to_string(), Value::Bool(true));
        }
        ProviderAction::Emit {
            event: LAUNCH_TASK_EVENT.to_string(),
            payload,
        }
    });
    std::iter::once(reconcile).chain(launches).collect()
}

/// 回了 `uiAccept`、还在等 `uiGo` 的调用。**没有执行任何东西。**
struct AwaitingGo {
    call: UiCall,
    /// 等 `uiGo` 的上限计时器（[`GO_WAIT_SLACK`]）。
    give_up: AbortHandle,
}

/// 等放行的 + 在跑的调用 + 最近结束的 callId（有界，先进先出淘汰）。
#[derive(Default)]
struct CallTable {
    awaiting: HashMap<String, AwaitingGo>,
    running: HashMap<String, AbortHandle>,
    finished: HashSet<String>,
    finished_order: VecDeque<String>,
}

impl CallTable {
    fn seen(&self, call_id: &str) -> bool {
        self.awaiting.contains_key(call_id)
            || self.running.contains_key(call_id)
            || self.finished.contains(call_id)
    }

    /// 记为结束：等放行的直接丢掉（永不执行），在跑的把中止句柄交给调用方。
    fn finish(&mut self, call_id: &str) -> Option<AbortHandle> {
        if let Some(awaiting) = self.awaiting.remove(call_id) {
            awaiting.give_up.abort();
        }
        let handle = self.running.remove(call_id);
        if self.finished.insert(call_id.to_string()) {
            self.finished_order.push_back(call_id.to_string());
            while self.finished_order.len() > FINISHED_CALL_HISTORY {
                if let Some(oldest) = self.finished_order.pop_front() {
                    self.finished.remove(&oldest);
                }
            }
        }
        handle
    }
}

/// 一条 control 连接上的 UI 提供者会话。连接断开就丢掉它（drop 时中止全部在途调用）；
/// 重连建新的，重新 hello。
pub(crate) struct UiProviderSession {
    dispatcher: Arc<dyn UiToolDispatcher>,
    outbound: mpsc::Sender<String>,
    calls: Arc<Mutex<CallTable>>,
    snapshots: Arc<SnapshotFence>,
    welcome: Option<UiProviderWelcome>,
    /// daemon 在被接受的 welcome 里声明了 `ui_call_handshake_v1`。否则不执行任何 `uiCall`。
    handshake: bool,
    /// daemon 在被接受的 welcome 里也声明了 `ui_tool_forward_v1`（S8b-3a）。否则放行后不交给
    /// `dispatcher`，照 S7 回 `uiBusy`（[`UnwiredUiToolDispatcher`]）。
    forwarding: bool,
}

impl UiProviderSession {
    pub(crate) fn new(
        dispatcher: Arc<dyn UiToolDispatcher>,
        outbound: mpsc::Sender<String>,
    ) -> Self {
        Self {
            dispatcher,
            outbound,
            calls: Arc::new(Mutex::new(CallTable::default())),
            snapshots: Arc::new(SnapshotFence::default()),
            welcome: None,
            handshake: false,
            forwarding: false,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn welcome(&self) -> Option<&UiProviderWelcome> {
        self.welcome.as_ref()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn in_flight_count(&self) -> usize {
        self.calls.lock().running.len()
    }

    /// 回了 `uiAccept`、还在等 `uiGo` 的调用数。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn awaiting_go_count(&self) -> usize {
        self.calls.lock().awaiting.len()
    }

    /// Setup can connect before the WebView registers its launch listener.
    pub(crate) fn replay_after_mount(&self) -> Option<ProviderAction> {
        self.welcome
            .as_ref()
            .filter(|welcome| welcome.accepted)
            .map(|_| ProviderAction::PullSnapshot(self.snapshots.issue()))
    }

    pub(crate) fn handle(&mut self, message: ControlDownlink) -> Vec<ProviderAction> {
        match message {
            ControlDownlink::UiProviderWelcome(welcome) => {
                let accepted = welcome.accepted;
                if !accepted {
                    warn!(reason = ?welcome.reason, "daemon declined this desktop as UI provider");
                } else {
                    debug!(primary = welcome.primary, host = ?welcome.host, "registered as UI provider");
                }
                self.handshake = accepted
                    && welcome
                        .capabilities
                        .iter()
                        .any(|c| c == capabilities::UI_CALL_HANDSHAKE_V1);
                if accepted && !self.handshake {
                    warn!("daemon does not support the UI call handshake; uiCall will be declined");
                }
                self.forwarding = self.handshake
                    && welcome
                        .capabilities
                        .iter()
                        .any(|c| c == capabilities::UI_TOOL_FORWARD_V1);
                self.welcome = Some(welcome);
                if accepted {
                    vec![ProviderAction::PullSnapshot(self.snapshots.issue())]
                } else {
                    Vec::new()
                }
            }
            ControlDownlink::UiCall(call) => {
                self.receive_call(call);
                Vec::new()
            }
            ControlDownlink::UiGo(go) => {
                self.release(go);
                Vec::new()
            }
            ControlDownlink::UiCancel(cancel) => {
                if !self.cancel(&cancel.call_id) {
                    debug!(call_id = %cancel.call_id, "uiCancel for a call that is not running");
                }
                Vec::new()
            }
            ControlDownlink::OrchestratorEvent(event) => {
                use cc_panes_orchestrator::notification::{HOOK_OBSERVED, HOST_NOTICE};
                if self.welcome.as_ref().is_some_and(|w| w.accepted) {
                    match event.event.as_str() {
                        HOOK_OBSERVED => return vec![ProviderAction::Hook(event.payload)],
                        HOST_NOTICE => return vec![ProviderAction::Notice(event.payload)],
                        _ => {}
                    }
                }
                if !FORWARDED_EVENTS.contains(&event.event.as_str()) {
                    warn!(event = %event.event, "orchestratorEvent with a name outside the allowlist dropped");
                    return Vec::new();
                }
                vec![ProviderAction::Emit {
                    event: event.event,
                    payload: event.payload,
                }]
            }
        }
    }

    /// 握手第一步：登记为「等放行」并回 `uiAccept`。**这里不执行任何东西。**
    fn receive_call(&self, call: UiCall) {
        let call_id = call.call_id.clone();
        let mut calls = self.calls.lock();
        if calls.seen(&call_id) {
            // 等放行的、在跑的，或最近已完成 / 已取消的：重复投递不能让工具再执行一次。
            warn!(call_id = %call_id, "duplicate uiCall ignored");
            return;
        }
        if !self.handshake {
            // 旧 daemon：没有 uiGo 可等，也不能不经握手就执行。可重试地拒绝。
            calls.finish(&call_id);
            let busy = ControlUplink::UiBusy(UiBusy {
                call_id: call_id.clone(),
                reason: Some(format!(
                    "daemon did not negotiate {}",
                    capabilities::UI_CALL_HANDSHAKE_V1
                )),
            });
            if self.outbound.try_send(busy.to_json()).is_err() {
                debug!(call_id = %call_id, "uiBusy could not be queued");
            }
            return;
        }
        let accept = ControlUplink::UiAccept(UiAccept {
            call_id: call_id.clone(),
        });
        if self.outbound.try_send(accept.to_json()).is_err() {
            // 接不了单就当没收到：daemon 到窗口结束判 UI_CALL_TIMEOUT（确定没执行）。
            warn!(call_id = %call_id, "uiAccept could not be queued; call dropped");
            calls.finish(&call_id);
            return;
        }
        // 期限从收到时起算（不是从任务第一次被调度起算）。
        let give_up_at =
            tokio::time::Instant::now() + Duration::from_millis(call.deadline_ms) + GO_WAIT_SLACK;
        let table = self.calls.clone();
        let id = call_id.clone();
        let give_up = tokio::spawn(async move {
            tokio::time::sleep_until(give_up_at).await;
            let mut calls = table.lock();
            if calls.awaiting.contains_key(&id) {
                debug!(call_id = %id, "no uiGo within the accept window; call dropped");
                calls.finish(&id);
            }
        })
        .abort_handle();
        calls.awaiting.insert(call_id, AwaitingGo { call, give_up });
    }

    /// 握手第二步：只有「等放行」表里的调用才执行，而且只执行一次（取出即删）。
    fn release(&self, go: UiGo) {
        let mut calls = self.calls.lock();
        let Some(awaiting) = calls.awaiting.remove(&go.call_id) else {
            // 已取消 / 已放弃 / 已在跑 / 从没收到过：都不执行。
            debug!(call_id = %go.call_id, "uiGo for a call that is not awaiting release ignored");
            return;
        };
        awaiting.give_up.abort();
        self.execute(
            &mut calls,
            awaiting.call,
            Duration::from_millis(go.deadline_ms),
        );
    }

    fn execute(&self, calls: &mut CallTable, call: UiCall, deadline: Duration) {
        let call_id = call.call_id.clone();
        // 调用方持锁到登记完成：任务即使立刻跑完，也要等登记之后才能从表里摘掉自己。
        // 没协商 `ui_tool_forward_v1` 的 daemon：照 S7 不执行（回 uiBusy）。
        let dispatch = if self.forwarding {
            self.dispatcher.dispatch(call)
        } else {
            UnwiredUiToolDispatcher.dispatch(call)
        };
        // 执行期限从收到 uiGo 时起算。
        let deadline_at = tokio::time::Instant::now() + deadline;
        let outbound = self.outbound.clone();
        let registry = self.calls.clone();
        let id = call_id.clone();
        let handle = tokio::spawn(async move {
            let frame = match tokio::time::timeout_at(deadline_at, dispatch).await {
                Ok(UiDispatchOutcome::Text(text)) => {
                    ControlUplink::UiResult(UiResult::ok(&id, text))
                }
                Ok(UiDispatchOutcome::ToolError(text)) => {
                    ControlUplink::UiResult(UiResult::tool_error(&id, text))
                }
                Ok(UiDispatchOutcome::Failed(error)) => {
                    ControlUplink::UiResult(UiResult::err(&id, error))
                }
                Ok(UiDispatchOutcome::NotReady(reason)) => ControlUplink::UiBusy(UiBusy {
                    call_id: id.clone(),
                    reason: Some(reason),
                }),
                // 已经开始执行了：到期放弃不代表没做（可能做了一半）。
                Err(_) => ControlUplink::UiResult(UiResult::err(
                    &id,
                    UiError::new(
                        codes::UI_CALL_EXECUTION_TIMEOUT,
                        format!(
                            "desktop execution deadline {}ms elapsed; the tool may have run",
                            deadline.as_millis()
                        ),
                    ),
                )),
            };
            // 先摘再发：摘不到说明已被取消，结果不再回传。
            if registry.lock().finish(&id).is_none() {
                return;
            }
            if outbound.send(frame.to_json()).await.is_err() {
                debug!(call_id = %id, "control link closed before the ui result could be sent");
            }
        });
        calls.running.insert(call_id, handle.abort_handle());
    }

    /// 撤销一个调用：等放行的直接丢掉（永不执行），在跑的中止且不回传结果。返回是否真的
    /// 在等或在跑。都不是的也记进历史：取消先于调用到达时，迟到的调用不再执行。
    pub(crate) fn cancel(&self, call_id: &str) -> bool {
        let mut calls = self.calls.lock();
        let awaiting = calls.awaiting.contains_key(call_id);
        match calls.finish(call_id) {
            Some(handle) => {
                handle.abort();
                true
            }
            None => awaiting,
        }
    }
}

impl Drop for UiProviderSession {
    fn drop(&mut self) {
        // 连接断了：daemon 已按 DESKTOP_DISCONNECTED 结束这些调用，结果没人收了；
        // 还在路上的快照也不再补播。
        self.snapshots.invalidate();
        let mut calls = self.calls.lock();
        for (_, awaiting) in calls.awaiting.drain() {
            awaiting.give_up.abort();
        }
        for (_, handle) in calls.running.drain() {
            handle.abort();
        }
    }
}

#[cfg(test)]
#[path = "ui_provider_link_tests.rs"]
mod tests;
