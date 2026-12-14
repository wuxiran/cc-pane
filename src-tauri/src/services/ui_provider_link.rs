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

use std::collections::HashMap;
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
    /// welcome 之后拉一次 `/api/orchestrator/snapshot`（§4.5）。
    PullSnapshot,
}

/// 快照 → 本地事件：每个工作流一次 `workflow-changed`（前端照常重查），
/// 每个待播报启动一次 `orchestrator-launch-task`（前端按 `sessionId` 去重）。
pub(crate) fn snapshot_actions(snapshot: &OrchestratorSnapshot) -> Vec<ProviderAction> {
    let workflows = snapshot.workflows.iter().map(|w| ProviderAction::Emit {
        event: WORKFLOW_CHANGED_EVENT.to_string(),
        payload: json!({ "id": w.id }),
    });
    let launches = snapshot
        .pending_launches
        .iter()
        .map(|launch| ProviderAction::Emit {
            event: LAUNCH_TASK_EVENT.to_string(),
            payload: launch.payload.clone(),
        });
    workflows.chain(launches).collect()
}

/// 一条 control 连接上的 UI 提供者会话。连接断开就丢掉它（drop 时中止全部在途调用）；
/// 重连建新的，重新 hello。
pub(crate) struct UiProviderSession {
    dispatcher: Arc<dyn UiToolDispatcher>,
    outbound: mpsc::Sender<String>,
    in_flight: Arc<Mutex<HashMap<String, AbortHandle>>>,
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
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            welcome: None,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn welcome(&self) -> Option<&UiProviderWelcome> {
        self.welcome.as_ref()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn in_flight_count(&self) -> usize {
        self.in_flight.lock().len()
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
                    vec![ProviderAction::PullSnapshot]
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
            ControlDownlink::OrchestratorEvent(event) => vec![ProviderAction::Emit {
                event: event.event,
                payload: event.payload,
            }],
        }
    }

    fn start_call(&self, call: UiCall) {
        let call_id = call.call_id.clone();
        // 锁住到登记完成：任务即使立刻跑完，也要等登记之后才能从表里摘掉自己。
        let mut in_flight = self.in_flight.lock();
        if in_flight.contains_key(&call_id) {
            warn!(call_id = %call_id, "duplicate uiCall ignored");
            return;
        }
        let deadline = Duration::from_millis(call.deadline_ms);
        let dispatch = self.dispatcher.dispatch(call);
        let outbound = self.outbound.clone();
        let registry = self.in_flight.clone();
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
            if registry.lock().remove(&id).is_none() {
                return;
            }
            if outbound.send(frame.to_json()).await.is_err() {
                debug!(call_id = %id, "control link closed before the ui result could be sent");
            }
        });
        in_flight.insert(call_id, handle.abort_handle());
    }

    /// 中止一个在途调用；它的结果不会回传。返回是否真的在跑。
    pub(crate) fn cancel(&self, call_id: &str) -> bool {
        match self.in_flight.lock().remove(call_id) {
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
        // 连接断了：daemon 已按 DESKTOP_DISCONNECTED 结束这些调用，结果没人收了。
        for (_, handle) in self.in_flight.lock().drain() {
            handle.abort();
        }
    }
}

#[cfg(test)]
#[path = "ui_provider_link_tests.rs"]
mod tests;
