mod host_launch;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use cc_panes_core::models::{
    CliTool, CreateSessionRequest as CoreCreateSessionRequest, LaunchProviderSelection,
    SshConnectionInfo, StoreCheckpointOutcome, TerminalCheckpoint, TerminalReplaySnapshot,
    TerminalSessionProvenance, WslLaunchInfo,
};
use cc_panes_core::models::{ResourcePolicyStatus, SessionResourcePolicy};
use cc_panes_core::services::hosted_work::HostedWork;
use cc_panes_core::services::keep_awake::{KeepAwakeService, KeepAwakeStatus};
use cc_panes_core::services::terminal_service::{KillReason, SessionOutput, SessionStatus};
use cc_panes_core::services::{
    DaemonOrchestratorStatus, ProviderSecretStore, SessionStatusInfo, SettingsService,
    SshCredentialService, TerminalAdoptionSnapshot, TerminalBackend, TerminalDaemonClient,
    DAEMON_CAPABILITY_ORCHESTRATOR_HOST,
};
use cc_panes_core::utils::error::AppError;
use cc_panes_core::utils::project_paths_equivalent;
use cc_panes_core::utils::{
    atomic_file, mint_birth_anchors, normalize_session_request_for_current_host,
};
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, RwLock};
use tracing::info;

use crate::orchestrator_control::{ControlConnection, OrchestratorControl, UplinkOutcome};
use crate::ui_provider::{DirectedQueue, DIRECTED_QUEUE_CAPACITY};
use crate::ws_emitter::WsEmitter;

mod admission;
mod claims;
mod control_ws;
mod create_session;
mod lifecycle_routes;
mod manifest;
mod replay_routes;
mod responses;
mod session_routes;
mod session_ws;
mod settings_reload;
mod wire;

pub(crate) use admission::BusyProbe;
use admission::{Admission, DesktopClientGuard};
pub(crate) use claims::{caller_instance, SessionClaim};
use claims::{claim_session, ensure_may_write, list_session_claims, release_session_claim};
#[cfg(test)]
use claims::{CLAIM_TTL_MAX_MS, CLAIM_TTL_MIN_MS, INSTANCE_HEADER};
use control_ws::ws_control;
#[cfg(test)]
use control_ws::ControlInboundMessage;
use create_session::{cancel_launch, create_session, request_runtime_kind};
use lifecycle_routes::{
    health, set_temporary_provider_secrets, set_temporary_ssh_password, shutdown, shutdown_if_idle,
    status, stopping,
};
pub use manifest::{generate_token, read_manifest, write_manifest};
use replay_routes::{
    get_session_output, get_session_recovery_snapshot, get_session_snapshot,
    upload_session_checkpoint,
};
pub(crate) use responses::authorize;
use responses::{
    app_error, internal_error, json_error, json_error_with_params, not_found, not_found_from_error,
};
use session_routes::{
    clear_job_memory_warning, find_session_by_launch, get_adoption_snapshot, get_redaction_stats,
    get_session_launch_env, get_session_provenance, get_session_status,
    get_terminal_flow_diagnostics, hook_status, kill_session, list_sessions,
    prepare_redact_gateway, resize_session, set_resource_policy, submit_session, write_session,
};
use session_ws::ws_session;
use settings_reload::SettingsReloadGate;
#[cfg(test)]
use settings_reload::{settings_reload_due, SETTINGS_RELOAD_MIN_INTERVAL};
pub use wire::{
    ClaimRequest, ClaimResponse, ControlWsQuery, CreateSessionRequest, CreateSessionResponse,
    DaemonManifest, DaemonStatus, FindByLaunchResponse, HealthResponse, HookStatusRequest,
    OutputQuery, ResizeRequest, ShutdownResponse, SubmitRequest, TemporaryProviderSecretsRequest,
    TemporarySshPasswordRequest, WriteRequest, WsQuery,
};

#[derive(Clone)]
pub struct DaemonConfig {
    pub(crate) web: Arc<std::sync::OnceLock<Arc<crate::web_companion::Owner>>>,
    inner: Arc<DaemonState>,
}

impl DaemonConfig {
    pub fn new(
        token: String,
        addr: SocketAddr,
        terminal_backend: Arc<dyn TerminalBackend>,
        ssh_credential_service: Arc<SshCredentialService>,
        ws_emitter: Arc<WsEmitter>,
        default_cwd: String,
    ) -> Self {
        let started_at = current_epoch_millis();
        let orchestrator = Arc::new(OrchestratorControl::default());
        ws_emitter.set_exit_control(&orchestrator);
        // Capture before the executable can be replaced, not on a later status call.
        let _ = cc_panes_core::utils::binary_identity::current_binary_sha256();
        let (shutdown_tx, _shutdown_rx) = watch::channel(false);
        Self {
            web: Default::default(),
            inner: Arc::new(DaemonState {
                token,
                addr,
                started_at,
                shutdown_tx,
                terminal_backend,
                ssh_credential_service,
                provider_secrets: parking_lot::Mutex::new(None),
                ws_emitter,
                default_cwd,
                last_activity: parking_lot::RwLock::new(HashMap::new()),
                admission: Default::default(),
                session_claims: parking_lot::RwLock::new(HashMap::new()),
                session_provenance: parking_lot::RwLock::new(HashMap::new()),
                restore_replacements: parking_lot::RwLock::new(HashMap::new()),
                session_visibility: RwLock::new(()),
                restore_creation_locks: parking_lot::Mutex::new(HashMap::new()),
                settings_reload: parking_lot::Mutex::new(SettingsReloadGate::default()),
                keep_awake: parking_lot::Mutex::new(None),
                busy_probes: parking_lot::Mutex::new(Vec::new()),
                hosted_work: Default::default(),
                orchestrator,
            }),
        }
    }

    /// 注册供应商密钥存储：必须与 daemon 里 `ProviderService` 用的是同一个实例，
    /// 主程序推来的密钥才会被启动解析读到。
    pub fn set_provider_secret_store(&self, store: Arc<ProviderSecretStore>) {
        *self.inner.provider_secrets.lock() = Some(store);
    }

    /// 注册保持唤醒服务，供 `/api/daemon/status` 报告当前是否持锁。
    pub fn set_keep_awake(&self, service: Arc<KeepAwakeService>) {
        *self.inner.keep_awake.lock() = Some(service);
    }

    pub fn token(&self) -> &str {
        &self.inner.token
    }

    pub fn addr(&self) -> SocketAddr {
        self.inner.addr
    }

    /// 路线 B 的 control 协议状态（UI 提供者、outbox、快照）。
    pub fn orchestrator(&self) -> &Arc<OrchestratorControl> {
        &self.inner.orchestrator
    }

    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.inner.shutdown_tx.subscribe()
    }

    pub(crate) fn terminal_backend(&self) -> &dyn TerminalBackend {
        self.inner.terminal_backend.as_ref()
    }

    pub(crate) fn terminal_backend_arc(&self) -> Arc<dyn TerminalBackend> {
        self.inner.terminal_backend.clone()
    }

    pub(crate) fn ws_emitter(&self) -> Arc<WsEmitter> {
        self.inner.ws_emitter.clone()
    }

    fn default_cwd(&self) -> &str {
        &self.inner.default_cwd
    }

    /// 刷新会话活跃时间——所有会话级 HTTP/WS 访问都算"仍被引用"
    /// （app 侧 WS 失败会退化成 HTTP 轮询，不能只看 WS 订阅）。
    pub(crate) fn touch_session(&self, session_id: &str) {
        self.inner
            .last_activity
            .write()
            .insert(session_id.to_string(), Instant::now());
    }

    /// 会话拆除：活跃时间与写权限租约一起丢弃，避免两张 map 随会话数无限增长。
    pub(crate) fn remove_session_activity(&self, session_id: &str) {
        self.forget_session_claim(session_id);
        self.inner.session_provenance.write().remove(session_id);
        self.inner
            .restore_replacements
            .write()
            .retain(|expected, replacement| expected != session_id && replacement != session_id);
        self.inner.last_activity.write().remove(session_id);
        self.inner.ws_emitter.cleanup_session(session_id);
    }

    pub(crate) fn session_activity_snapshot(&self) -> HashMap<String, Instant> {
        self.inner.last_activity.read().clone()
    }

    pub(crate) fn has_active_subscriber(&self, session_id: &str) -> bool {
        self.inner.ws_emitter.has_active_subscriber(session_id)
    }
}

struct DaemonState {
    token: String,
    addr: SocketAddr,
    started_at: u64,
    shutdown_tx: watch::Sender<bool>,
    terminal_backend: Arc<dyn TerminalBackend>,
    ssh_credential_service: Arc<SshCredentialService>,
    /// 供应商密钥存储：接收桌面主程序推过来的临时值（见 `set_provider_secret_store`）。
    provider_secrets: parking_lot::Mutex<Option<Arc<ProviderSecretStore>>>,
    ws_emitter: Arc<WsEmitter>,
    default_cwd: String,
    /// 会话最后活跃时间（HTTP 访问 / WS 连接 / WS 入站输入均刷新），
    /// 供 session_reaper 做孤儿过期判定。
    last_activity: parking_lot::RwLock<HashMap<String, Instant>>,
    admission: parking_lot::Mutex<Admission>,
    /// Non-PTY work hosted by this process (ACP turns, bot mesh turns, automation
    /// runs). Any probe returning true makes the daemon non-idle.
    busy_probes: parking_lot::Mutex<Vec<BusyProbe>>,
    hosted_work: HostedWork,
    /// 会话写权限租约（docs/61 阶段 2）。
    ///
    /// daemon 是唯一同时持有 PTY、连接生命周期与全部客户端视图的一方，
    /// 所以裁决必须发生在这里——放到 SQLite 里做 CAS 消不掉 attach 前的 TOCTOU 窗口。
    ///
    /// 语义刻意做成**「有租约才强制」**：没有任何实例 claim 过的会话，写入照旧放行。
    /// 否则运行中的旧版客户端（不会发实例头）会在升级瞬间全部失去输入能力。
    session_claims: parking_lot::RwLock<HashMap<String, SessionClaim>>,
    /// Immutable daemon-side PTY birth evidence. It is exposed separately from mutable layout
    /// observations so a later app instance can prove that a saved anchor still refers to the
    /// exact live PTY it was created for.
    session_provenance: parking_lot::RwLock<HashMap<String, TerminalSessionProvenance>>,
    /// Idempotency aliases for restore requests whose original PTY was already gone. The alias
    /// stays daemon-local and prevents a second app instance from spawning another replacement
    /// for the same saved session while the first replacement is still live.
    restore_replacements: parking_lot::RwLock<HashMap<String, String>>,
    /// Creation visibility fence. Every externally observable session operation takes a read
    /// guard; create holds the write guard until provenance and the initial claim are registered.
    session_visibility: RwLock<()>,
    restore_creation_locks:
        parking_lot::Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    /// create_session 前的设置重读闸（服务句柄 + 上次重读时刻）。
    settings_reload: parking_lot::Mutex<SettingsReloadGate>,
    /// 保持唤醒服务（启动时注册）；None = 未启用（测试 / 嵌入场景）。
    keep_awake: parking_lot::Mutex<Option<Arc<KeepAwakeService>>>,
    /// 路线 B control 协议 v1：UI 提供者注册表、launch outbox、宿主状态（docs/123 §4）。
    orchestrator: Arc<OrchestratorControl>,
}

pub fn router(config: DaemonConfig) -> Router {
    let mut app = Router::new();
    if let Some(gate) = config.orchestrator().heavy.get() {
        app = app.nest_service(
            cc_panes_core::services::heavy_job_wire::PRIVATE_PATH,
            gate.private_router(config.token()),
        );
    }
    app.route("/api/health", get(health))
        .route("/api/daemon/status", get(status))
        .route("/api/daemon/shutdown", post(shutdown))
        .route(
            TerminalDaemonClient::IDLE_SHUTDOWN_PATH,
            post(shutdown_if_idle),
        )
        .route(
            cc_panes_core::services::web_companion::PATH,
            post(crate::web_companion::dispatch),
        )
        .route(
            "/api/ssh-credentials/temporary",
            post(set_temporary_ssh_password),
        )
        .route(
            "/api/provider-secrets/temporary",
            post(set_temporary_provider_secrets),
        )
        .route("/api/sessions", post(create_session))
        .route("/api/launches/{launch_id}", delete(cancel_launch))
        .route("/api/sessions", get(list_sessions))
        .route("/api/sessions/{id}/status", get(get_session_status))
        .route(
            "/api/sessions/{id}/output-flow",
            get(get_terminal_flow_diagnostics),
        )
        .route(
            "/api/sessions-by-launch/{launch_id}",
            get(find_session_by_launch),
        )
        .route("/api/sessions/{id}/hook-status", post(hook_status))
        .route("/api/sessions/{id}/launch-env", get(get_session_launch_env))
        .route("/api/sessions/{id}/redactions", get(get_redaction_stats))
        .route("/api/redact-gateway/prepare", post(prepare_redact_gateway))
        .route(
            "/api/sessions/{id}/resource-policy",
            post(set_resource_policy),
        )
        .route(
            "/api/sessions/{id}/job-memory-warning/clear",
            post(clear_job_memory_warning),
        )
        .route("/api/sessions/{id}/output", get(get_session_output))
        .route("/api/sessions/{id}/snapshot", get(get_session_snapshot))
        .route(
            "/api/sessions/{id}/recovery-snapshot",
            get(get_session_recovery_snapshot),
        )
        .route(
            "/api/sessions/{id}/checkpoint",
            // 显式 16MB body 上限：axum 默认 2MB 会把大照片静默 413（M3b 风险表）。
            post(upload_session_checkpoint)
                .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        .route("/api/sessions/{id}/write", post(write_session))
        .route("/api/sessions/{id}/submit", post(submit_session))
        .route("/api/sessions/{id}/resize", post(resize_session))
        .route(
            "/api/sessions/adoption-snapshot",
            get(get_adoption_snapshot),
        )
        .route("/api/sessions/claims", get(list_session_claims))
        .route(
            "/api/sessions/identity",
            get(crate::identity_routes::list_identity_events),
        )
        .route("/api/sessions/{id}/provenance", get(get_session_provenance))
        .route("/api/sessions/{id}/claim", post(claim_session))
        .route("/api/sessions/{id}/claim", delete(release_session_claim))
        .route("/api/sessions/{id}", delete(kill_session))
        .route(
            cc_panes_api::control::ORCHESTRATOR_SNAPSHOT_PATH,
            get(crate::orchestrator_control::get_snapshot),
        )
        .route(
            "/api/orchestrator/rotate-token",
            post(crate::orchestrator_host::routes::rotate),
        )
        .route(
            "/api/orchestrator/handover",
            post(crate::orchestrator_host::routes::handover),
        )
        .route(
            cc_panes_core::services::shared_mcp_owner::PATH,
            post(crate::shared_mcp_owner::dispatch),
        )
        .route("/ws/control", get(ws_control))
        .route("/ws/{id}", get(ws_session))
        .with_state(config)
}

async fn terminal_io<T: Send + 'static>(
    operation: impl FnOnce() -> cc_panes_core::utils::AppResult<T> + Send + 'static,
) -> cc_panes_core::utils::AppResult<T> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

fn current_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub async fn wait_for_shutdown(mut shutdown_rx: watch::Receiver<bool>) {
    while !*shutdown_rx.borrow_and_update() {
        if shutdown_rx.changed().await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "orchestrator_control_ws_tests.rs"]
mod orchestrator_control_ws_tests;

#[cfg(test)]
#[path = "orchestrator_host_ws_tests.rs"]
mod orchestrator_host_ws_tests;

#[cfg(test)]
#[path = "shared_mcp_owner_tests.rs"]
mod shared_mcp_owner_tests;
