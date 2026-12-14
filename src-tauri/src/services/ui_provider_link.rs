//! 桌面作为 UI 提供者（docs/123 §4）：control 协议 v1 的桌面侧状态机。
//!
//! 这里不碰 tauri：I/O（WS 收发、`app.emit`、拉快照）留在
//! `terminal_daemon_control_link`，本模块只把下行消息变成「要做的事」，并在
//! tokio 任务里执行 `uiCall`、把结果写进出站队列。
//!
//! **开关**：只有 `orchestrator.host != "desktop"` 时桌面才发 hello、才处理本协议的
//! 下行；默认 `desktop` 下行为与旧桌面完全一样（本协议消息一律忽略）。
//!
//! **工具分发**：真正的 (b) 类 UI 工具实现在 `McpToolHandler` 里，S6 正把它搬进
//! `cc-panes-orchestrator`。这里经 [`UiToolDispatcher`] 端口接入；在 S8 装上真实实现
//! 之前，默认的 [`UnwiredUiToolDispatcher`] 对每个调用回 `uiBusy`，daemon 侧得到
//! `DESKTOP_NOT_READY`（可重试），不会假装执行成功。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, ControlUplink, LaunchAck, OrchestratorSnapshot, UiBusy,
    UiCall, UiError, UiProviderHello, UiProviderWelcome, UiResult, CONTROL_PROTOCOL_VERSION,
    ORCHESTRATOR_PROTOCOL_VERSION,
};
use cc_panes_core::models::settings::OrchestratorSettings;
use futures_util::future::BoxFuture;
use parking_lot::{Mutex, RwLock};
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
    LAUNCH_TASK_EVENT,
    "task-binding-changed",
    cc_panes_core::events::ORCHESTRATION_PIPE_EVENT,
    "history-updated",
    "plan-recorded",
];

/// 已结束（完成 / 取消）的 callId 记多少个，用来认出迟到的重复 `uiCall`。
pub(crate) const FINISHED_CALL_HISTORY: usize = 1024;

/// 出站（桌面 → daemon）协议帧的队列容量。daemon 侧每条连接最多 64 个在途调用，
/// 结果帧一个调用一条，所以这里装得下全部在途结果。
pub(crate) const OUTBOUND_CAPACITY: usize = 128;

/// 设置里的开关（docs/123 §8 S7 / S8）。默认 `desktop`：桌面自己当宿主，不注册 UI 提供者。
pub(crate) fn ui_provider_enabled(settings: &OrchestratorSettings) -> bool {
    !settings.desktop_is_host()
}

/// 本桌面的 hello。**不声明 `workflow_lease_v1`**：租约语义（S1）落地前声明它，
/// daemon 就会以为可以安全地驱动工作流。
pub(crate) fn hello(instance_id: &str) -> UiProviderHello {
    UiProviderHello {
        protocol: CONTROL_PROTOCOL_VERSION,
        instance_id: instance_id.to_string(),
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::ORCHESTRATOR_EVENT_V1.to_string(),
        ],
        orchestrator_protocol: ORCHESTRATOR_PROTOCOL_VERSION,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        bridge_endpoint: None,
    }
}

/// 前端建好标签后回执（§6.3）。前端接线随 S9。
#[allow(dead_code)]
pub(crate) fn launch_ack_message(session_id: &str, tab_id: Option<&str>) -> String {
    ControlUplink::LaunchAck(LaunchAck {
        session_id: session_id.to_string(),
        tab_id: tab_id.map(str::to_string),
    })
    .to_json()
}

/// 一次 UI 工具执行的结果。`Text` / `Failed` 由真实分发（S8）构造。
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum UiDispatchOutcome {
    /// 工具原始返回字符串，原样回传。
    Text(String),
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

fn dispatcher_slot() -> &'static RwLock<Arc<dyn UiToolDispatcher>> {
    static SLOT: OnceLock<RwLock<Arc<dyn UiToolDispatcher>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(Arc::new(UnwiredUiToolDispatcher)))
}

/// 装上真实的 UI 工具分发（S8 在组合根里调用）。
#[allow(dead_code)]
pub(crate) fn set_ui_tool_dispatcher(dispatcher: Arc<dyn UiToolDispatcher>) {
    *dispatcher_slot().write() = dispatcher;
}

pub(crate) fn current_ui_tool_dispatcher() -> Arc<dyn UiToolDispatcher> {
    dispatcher_slot().read().clone()
}

/// 交给 I/O 层去做的事。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ProviderAction {
    /// 以原事件名、原 payload 发本地事件（受 WebView 门禁约束）。
    Emit { event: String, payload: Value },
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

/// 在跑的调用 + 最近结束的 callId（有界，先进先出淘汰）。
#[derive(Default)]
struct CallTable {
    running: HashMap<String, AbortHandle>,
    finished: HashSet<String>,
    finished_order: VecDeque<String>,
}

impl CallTable {
    fn seen(&self, call_id: &str) -> bool {
        self.running.contains_key(call_id) || self.finished.contains(call_id)
    }

    fn finish(&mut self, call_id: &str) -> Option<AbortHandle> {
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

    pub(crate) fn handle(&mut self, message: ControlDownlink) -> Vec<ProviderAction> {
        match message {
            ControlDownlink::UiProviderWelcome(welcome) => {
                let accepted = welcome.accepted;
                if !accepted {
                    warn!(reason = ?welcome.reason, "daemon declined this desktop as UI provider");
                } else {
                    debug!(primary = welcome.primary, host = ?welcome.host, "registered as UI provider");
                }
                self.welcome = Some(welcome);
                if accepted {
                    vec![ProviderAction::PullSnapshot(self.snapshots.issue())]
                } else {
                    Vec::new()
                }
            }
            ControlDownlink::UiCall(call) => {
                self.start_call(call);
                Vec::new()
            }
            ControlDownlink::UiCancel(cancel) => {
                if !self.cancel(&cancel.call_id) {
                    debug!(call_id = %cancel.call_id, "uiCancel for a call that is not running");
                }
                Vec::new()
            }
            ControlDownlink::OrchestratorEvent(event) => {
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

    fn start_call(&self, call: UiCall) {
        let call_id = call.call_id.clone();
        // 锁住到登记完成：任务即使立刻跑完，也要等登记之后才能从表里摘掉自己。
        let mut calls = self.calls.lock();
        if calls.seen(&call_id) {
            // 在跑的，或最近已完成 / 已取消的：重复投递不能让工具再执行一次。
            warn!(call_id = %call_id, "duplicate uiCall ignored");
            return;
        }
        let deadline = Duration::from_millis(call.deadline_ms);
        let dispatch = self.dispatcher.dispatch(call);
        let outbound = self.outbound.clone();
        let registry = self.calls.clone();
        let id = call_id.clone();
        let handle = tokio::spawn(async move {
            let frame = match tokio::time::timeout(deadline, dispatch).await {
                Ok(UiDispatchOutcome::Text(text)) => {
                    ControlUplink::UiResult(UiResult::ok(&id, text))
                }
                Ok(UiDispatchOutcome::Failed(error)) => {
                    ControlUplink::UiResult(UiResult::err(&id, error))
                }
                Ok(UiDispatchOutcome::NotReady(reason)) => ControlUplink::UiBusy(UiBusy {
                    call_id: id.clone(),
                    reason: Some(reason),
                }),
                Err(_) => ControlUplink::UiResult(UiResult::err(
                    &id,
                    UiError::new(
                        codes::UI_CALL_TIMEOUT,
                        format!("desktop deadline {}ms elapsed", deadline.as_millis()),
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

    /// 中止一个在途调用；它的结果不会回传。返回是否真的在跑。没在跑的也记进历史：
    /// 取消先于调用到达时，迟到的调用不再执行。
    pub(crate) fn cancel(&self, call_id: &str) -> bool {
        match self.calls.lock().finish(call_id) {
            Some(handle) => {
                handle.abort();
                true
            }
            None => false,
        }
    }
}

impl Drop for UiProviderSession {
    fn drop(&mut self) {
        // 连接断了：daemon 已按 DESKTOP_DISCONNECTED 结束这些调用，结果没人收了；
        // 还在路上的快照也不再补播。
        self.snapshots.invalidate();
        for (_, handle) in self.calls.lock().running.drain() {
            handle.abort();
        }
    }
}

#[cfg(test)]
#[path = "ui_provider_link_tests.rs"]
mod tests;
