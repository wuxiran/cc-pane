//! daemon 侧的路线 B control 协议 v1（docs/123 §4）：UI 提供者注册、launch outbox、
//! `GET /api/orchestrator/snapshot`。
//!
//! 工作流快照读本任期的 follower，launch outbox 与 daemon 进程同寿。

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use cc_panes_api::control::{
    capabilities, ControlUplink, OrchestratorHostState, OrchestratorSnapshot, PendingLaunch,
    CONTROL_PROTOCOL_VERSION,
};
use cc_panes_core::services::WorkflowService;
use parking_lot::{Mutex, RwLock};
use serde_json::Value;
use std::sync::Weak;
use tracing::{debug, warn};

use crate::orchestrator_host::link::HostLink;
use crate::server::{authorize, DaemonConfig};
use crate::ui_provider::{DirectedQueue, UiProviderRegistry};

/// 一条 control 连接在协议层面的身份。
pub struct ControlConnection {
    pub conn_id: u64,
    /// `kind=desktop`。web 等其他 kind 的连接不参与 UI 提供者选举（§4.3）。
    pub is_desktop: bool,
    pub queue: DirectedQueue,
}

/// 一条入站文本在协议 v1 层面的处置结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UplinkOutcome {
    /// 不是本协议的消息，交给旧解析器。
    NotMine,
    Handled,
    /// 这条连接已不能可靠地承载协议（welcome 入不了队），必须关闭。
    Close,
}

/// 无桌面时建的会话等桌面上线后变成标签（§6.3）。只放内存：寿命不超过 PTY。
#[derive(Default)]
pub struct LaunchOutbox {
    entries: Mutex<Vec<PendingLaunch>>,
}

impl LaunchOutbox {
    /// 放入（同一会话重复放入时覆盖，位置不变）。S9 的 daemon `announce_launch` 调用。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn push(&self, session_id: &str, payload: Value) {
        let mut entries = self.entries.lock();
        if let Some(entry) = entries.iter_mut().find(|e| e.session_id == session_id) {
            entry.payload = payload;
            return;
        }
        entries.push(PendingLaunch {
            session_id: session_id.to_string(),
            payload,
        });
    }

    /// 出队：primary 桌面回执 `launchAck`，或会话退出。返回是否真的移除了。
    pub fn remove(&self, session_id: &str) -> bool {
        let mut entries = self.entries.lock();
        let before = entries.len();
        entries.retain(|e| e.session_id != session_id);
        before != entries.len()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.entries
            .lock()
            .iter()
            .any(|launch| launch.session_id == id)
    }

    pub fn list(&self) -> Vec<PendingLaunch> {
        self.entries.lock().clone()
    }
}

pub struct OrchestratorControl {
    pub(crate) shared_mcp:
        std::sync::OnceLock<std::sync::Arc<cc_panes_core::services::SharedMcpService>>,
    pub(crate) heavy: std::sync::OnceLock<crate::orchestrator_host::heavy::DaemonGate>,
    providers: UiProviderRegistry,
    outbox: LaunchOutbox,
    pub(crate) pty_notices: tokio::sync::broadcast::Sender<(
        String,
        cc_panes_core::services::terminal_service::SessionStatus,
    )>,
    pub(crate) notices: crate::orchestrator_host::notices::DigestQueue,
    pub(crate) exits:
        std::sync::OnceLock<std::sync::Arc<crate::orchestrator_host::exit_writer::ExitQueue>>,
    host: RwLock<OrchestratorHostState>,
    /// 与宿主 supervisor 共享：桌面连接分类、交接请求、状态细节（S8）。
    host_link: HostLink,
    workflows: RwLock<Weak<WorkflowService>>,
}

impl Default for OrchestratorControl {
    fn default() -> Self {
        Self::with_providers(UiProviderRegistry::default())
    }
}

impl OrchestratorControl {
    pub fn with_providers(providers: UiProviderRegistry) -> Self {
        Self {
            providers,
            shared_mcp: Default::default(),
            heavy: Default::default(),
            outbox: LaunchOutbox::default(),
            pty_notices: tokio::sync::broadcast::channel(128).0,
            notices: Default::default(),
            exits: std::sync::OnceLock::new(),
            host: RwLock::new(OrchestratorHostState::vacant()),
            host_link: HostLink::default(),
            workflows: RwLock::default(),
        }
    }

    /// Load the per-installation digest before starting the host or admitting
    /// control connections. A previous daemon may still be draining.
    pub(crate) fn enable_notice_store(self: &std::sync::Arc<Self>, data_dir: &std::path::Path) {
        self.notices.enable_store(self, data_dir);
    }

    /// Create the exit queue before any term installs a writer, so a PTY that
    /// exits while no daemon term is writing (startup, between terms) is buffered
    /// and relayed instead of dropped: a desktop without its own term skips
    /// mirrored exits, which would leave the binding running forever.
    pub(crate) fn enable_exit_queue(&self, data_dir: &std::path::Path) {
        self.exits.get_or_init(|| {
            crate::orchestrator_host::exit_writer::ExitQueue::new(data_dir.to_path_buf())
        });
    }

    pub fn host_link(&self) -> &HostLink {
        &self.host_link
    }

    pub fn providers(&self) -> &UiProviderRegistry {
        &self.providers
    }

    pub fn outbox(&self) -> &LaunchOutbox {
        &self.outbox
    }

    pub fn terminal_exit(&self, session_id: &str, code: i32) {
        self.outbox().remove(session_id);
        if let Some(queue) = self.exits.get() {
            queue.record(session_id, code);
        }
    }

    pub fn host_state(&self) -> OrchestratorHostState {
        self.host.read().clone()
    }

    /// S8 在取得 / 交出宿主身份时更新；welcome 与快照都读它。
    pub fn set_host_state(&self, host: OrchestratorHostState) {
        *self.host.write() = host;
    }

    #[cfg(test)]
    pub fn workflows(&self) -> std::sync::Arc<WorkflowService> {
        self.workflows.read().upgrade().expect("active term driver")
    }

    pub fn set_workflows(&self, workflows: Weak<WorkflowService>) {
        *self.workflows.write() = workflows;
    }

    pub fn snapshot(&self) -> OrchestratorSnapshot {
        OrchestratorSnapshot {
            protocol: CONTROL_PROTOCOL_VERSION,
            host: self.host_state(),
            workflows: self
                .workflows
                .read()
                .upgrade()
                .and_then(|service| service.list(true, 1000).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|workflow| cc_panes_api::control::WorkflowStamp {
                    id: workflow.id,
                    updated_at: workflow.updated_at,
                })
                .collect(),
            pending_launches: self.outbox.list(),
            pending_notifications: self.notices.snapshot(),
        }
    }

    /// 尝试按协议 v1 处理一条入站文本。`NotMine` 时调用方继续交给终端 daemon 既有的
    /// `ControlInboundMessage` 解析器（行为与旧版相同）；`Close` 时调用方必须关闭连接。
    pub fn handle_text(&self, conn: &ControlConnection, text: &str) -> UplinkOutcome {
        match ControlUplink::parse(text) {
            Ok(Some(message)) => self.handle_uplink(conn, message),
            Ok(None) => UplinkOutcome::NotMine,
            Err(error) => {
                // 不是带 type 的 JSON，或者是本协议类型但字段坏了。前者旧解析器也会忽略；
                // 后者说明两侧契约漂移，必须留痕。
                warn!(conn_id = conn.conn_id, %error, "control frame is not a valid protocol v1 message");
                UplinkOutcome::NotMine
            }
        }
    }

    pub fn handle_uplink(&self, conn: &ControlConnection, message: ControlUplink) -> UplinkOutcome {
        match message {
            ControlUplink::UiProviderHello(hello) => {
                if !conn.is_desktop {
                    debug!(
                        conn_id = conn.conn_id,
                        "ui provider hello from a non-desktop connection ignored"
                    );
                    return UplinkOutcome::Handled;
                }
                // 宿主选举（§3.4）只看 hello 是否声明了 `host_coordination_v1`，不管是否被接受为
                // 提供者：没声明的桌面会无条件起自己的监听，按旧桌面让出。
                self.host_link.hello_with_services(
                    conn.conn_id,
                    hello.orchestrator_protocol,
                    hello.has_capability(capabilities::HOST_COORDINATION_V1),
                    hello.has_capability(capabilities::WORKFLOW_LEASE_V1),
                    hello.has_capability(capabilities::AUTOMATION_HOST_V1),
                    hello.has_capability(capabilities::TASK_QUEUE_HOST_V1),
                );
                if self
                    .providers
                    .register(conn.conn_id, &hello, &conn.queue, &self.host_state())
                    .is_err()
                {
                    // welcome 没能入队：登记已撤销，关掉连接让桌面重连后重新 hello。
                    return UplinkOutcome::Close;
                }
                self.notices.flush(self.providers());
            }
            ControlUplink::UiAccept(accept) => {
                self.providers.on_accept(conn.conn_id, accept);
            }
            ControlUplink::UiResult(result) => {
                self.providers.on_result(conn.conn_id, result);
            }
            ControlUplink::UiBusy(busy) => {
                self.providers.on_busy(conn.conn_id, busy);
            }
            ControlUplink::LaunchAck(ack) => {
                // §6.3：只认 primary 的回执——标签建在 primary 上，别的实例回执不代表已经可见。
                if !self.providers.is_primary(conn.conn_id) {
                    debug!(conn_id = conn.conn_id, session_id = %ack.session_id, "launchAck from a non-primary connection ignored");
                    return UplinkOutcome::Handled;
                }
                self.outbox.remove(&ack.session_id);
            }
        }
        UplinkOutcome::Handled
    }

    /// 连接建立（宿主选举要知道有哪些桌面连着、多久没 hello）。
    pub fn connection_opened(&self, conn: &ControlConnection) {
        self.host_link
            .connection_opened(conn.conn_id, conn.is_desktop);
    }

    /// Primary can change without a new hello on the promoted connection.
    /// Re-use the directed queue so a secondary never opens these tabs.
    pub fn replay_pending_launches(&self) {
        if self.providers.primary_instance().is_none() {
            return;
        }
        for launch in self.outbox.list() {
            let mut payload = launch.payload;
            if let Some(object) = payload.as_object_mut() {
                object.insert("replayed".into(), true.into());
            }
            if !self.providers.send_to_primary(
                &cc_panes_api::control::ControlDownlink::OrchestratorEvent(
                    cc_panes_api::control::OrchestratorEvent {
                        event: cc_panes_orchestrator::service::ports::events::LAUNCH_TASK.into(),
                        payload,
                    },
                ),
            ) {
                break;
            }
        }
    }

    /// 连接结束。
    pub fn connection_closed(&self, conn: &ControlConnection) {
        let primary = self.providers.is_primary(conn.conn_id);
        self.providers.unregister(conn.conn_id);
        self.notices.disconnected(conn.conn_id, self.providers());
        self.host_link.connection_closed(conn.conn_id);
        if primary {
            self.replay_pending_launches();
        }
    }
}

/// `GET /api/orchestrator/snapshot`（§4.5）。
pub async fn get_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<OrchestratorSnapshot>, (StatusCode, Json<Value>)> {
    authorize(&headers, config.token())?;
    let instance = crate::server::caller_instance(&headers);
    let control = config.orchestrator().clone();
    let snapshot = tokio::task::spawn_blocking(move || {
        let mut snapshot = control.snapshot();
        if instance.is_some() && instance != control.providers().primary_instance() {
            snapshot.pending_launches.clear();
        }
        snapshot
    })
    .await
    .map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error":"snapshot unavailable"})),
        )
    })?;
    Ok(Json(snapshot))
}

#[cfg(test)]
#[path = "orchestrator_control_tests.rs"]
mod tests;
