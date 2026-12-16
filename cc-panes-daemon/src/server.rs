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

const MANIFEST_FILE: &str = "daemon-manifest.json";
/// Server-side launch deadline. The handler returns promptly while the blocking worker is
/// cancelled/cleaned asynchronously, so a slow WSL or hook step cannot leave the client waiting.
const DAEMON_CREATE_DEADLINE: Duration = Duration::from_secs(45);
/// create_session 前重读 config.toml 的最小间隔：app 保存设置后新会话应立即拿到
/// 新值，但批量恢复 30 个会话时不能把同一份文件读 30 遍。
const SETTINGS_RELOAD_MIN_INTERVAL: Duration = Duration::from_secs(2);

/// 限频判定（纯函数便于测试）：从未重读过或距上次 ≥ 间隔才允许。
fn settings_reload_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= SETTINGS_RELOAD_MIN_INTERVAL)
}

fn summarize_terminal_input(data: &str) -> serde_json::Value {
    serde_json::json!({ "charCount": data.chars().count(), "utf8Bytes": data.len() })
}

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

    fn keep_awake_status(&self) -> Option<KeepAwakeStatus> {
        self.inner
            .keep_awake
            .lock()
            .as_ref()
            .map(|service| service.status())
    }

    /// 注册设置服务，使 create_session 前能限频重读 config.toml（见 `reload_settings_if_due`）。
    pub fn set_settings_service(&self, settings: Arc<SettingsService>) {
        self.inner.settings_reload.lock().service = Some(settings);
    }

    /// 建会话前重读设置：文件没变时 ≤ 每 2 s 一次（批量恢复不狂读文件）；文件变了立刻重读
    /// ——隐私开关（如脱敏网关）刚打开就建会话，不能拿旧值决定直连（docs/117）。
    /// 读/解析失败只记日志并沿用内存旧值：半写瞬态不该让建会话失败，也绝不回落默认值
    /// （`reload_from_disk` 已保证）。返回是否真的发起了一次重读（测试用）。
    pub(crate) fn reload_settings_if_due(&self) -> bool {
        let now = Instant::now();
        let service = {
            let mut gate = self.inner.settings_reload.lock();
            let Some(service) = gate.service.clone() else {
                return false;
            };
            let stamp = config_stamp(service.config_path());
            let changed = stamp.is_some() && stamp != gate.last_stamp;
            if !changed && !settings_reload_due(gate.last_reload_at, now) {
                return false;
            }
            gate.last_reload_at = Some(now);
            gate.last_stamp = stamp;
            service
        };
        if service.config_path().exists() {
            if let Err(error) = service.reload_from_disk() {
                tracing::warn!(
                    error = %error,
                    "create_session: settings reload failed; keeping in-memory settings"
                );
            }
        }
        true
    }

    /// 立刻重读设置（不受 2 s 限频），返回重读后的设置服务。脱敏网关启动预检用：
    /// app 刚打开开关就建会话时，daemon 不能拿 2 s 前的旧值决定「直连还是走网关」。
    pub(crate) fn force_reload_settings(&self) -> Option<Arc<SettingsService>> {
        let service = {
            let mut gate = self.inner.settings_reload.lock();
            let service = gate.service.clone()?;
            gate.last_reload_at = Some(Instant::now());
            gate.last_stamp = config_stamp(service.config_path());
            service
        };
        if service.config_path().exists() {
            if let Err(error) = service.reload_from_disk() {
                tracing::warn!(error = %error, "redact gateway prepare: settings reload failed");
            }
        }
        Some(service)
    }

    fn restore_creation_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.inner.restore_creation_locks.lock();
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(session_id).and_then(std::sync::Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(session_id.to_owned(), Arc::downgrade(&lock));
        lock
    }

    pub fn token(&self) -> &str {
        &self.inner.token
    }

    pub fn addr(&self) -> SocketAddr {
        self.inner.addr
    }

    pub fn status(&self) -> DaemonStatus {
        let session_count = self
            .inner
            .terminal_backend
            .get_all_status()
            .map(|sessions| sessions.len())
            .unwrap_or(0);
        DaemonStatus {
            status: "ok".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            binary_sha256: cc_panes_core::utils::binary_identity::current_binary_sha256()
                .map(str::to_owned),
            pid: std::process::id(),
            addr: self.inner.addr.to_string(),
            started_at: self.inner.started_at,
            session_count,
            desktop_client_count: self.desktop_client_count(),
            claims_supported: true,
            keep_awake: self.keep_awake_status(),
            capabilities: {
                let mut caps = vec![
                    DAEMON_CAPABILITY_ORCHESTRATOR_HOST.to_string(),
                    TerminalDaemonClient::IDLE_SHUTDOWN_CAPABILITY.into(),
                ];
                if self.orchestrator().heavy.get().is_some() {
                    caps.push(cc_panes_core::services::heavy_job_wire::OWNER_CAPABILITY.into());
                }
                if self.web.get().is_some() {
                    // v1 too: an older desktop may still delegate; the grant applies either way.
                    caps.push(cc_panes_core::services::web_companion::CAPABILITY.into());
                    caps.push(cc_panes_core::services::web_companion::LEGACY_CAPABILITY.into());
                }
                if crate::shared_mcp_owner::active(self) {
                    caps.push(cc_panes_core::services::shared_mcp_owner::CAPABILITY.into());
                }
                caps
            },
            orchestrator: Some(self.inner.orchestrator.host_link().detail()),
        }
    }

    /// 当前保持控制 WS 连接的桌面客户端数。前端孤儿对账据此 fail-closed：
    /// >1 说明多个桌面实例共享本 daemon，任何单实例的"引用全集"都是残缺视图。
    pub(crate) fn desktop_client_count(&self) -> usize {
        self.inner.admission.lock().desktops.len()
    }

    /// 申请或续租一条会话的写权限。
    ///
    /// 同一 owner 重复调用即续租（幂等）；租约过期后任何实例都可以接手。
    /// 返回 `Err(existing_owner)` 表示会话正被别的实例持有。
    pub(crate) fn try_claim_session(
        &self,
        session_id: &str,
        owner: &str,
        ttl_ms: Option<u64>,
    ) -> Result<SessionClaim, String> {
        let ttl = ttl_ms
            .unwrap_or(CLAIM_TTL_DEFAULT_MS)
            .clamp(CLAIM_TTL_MIN_MS, CLAIM_TTL_MAX_MS);
        let now = Instant::now();
        let mut claims = self.inner.session_claims.write();

        if let Some(existing) = claims.get(session_id) {
            if existing.is_live(now) && existing.owner != owner {
                return Err(existing.owner.clone());
            }
        }

        let claim = SessionClaim {
            owner: owner.to_string(),
            expires_at: now + Duration::from_millis(ttl),
        };
        claims.insert(session_id.to_string(), claim.clone());
        Ok(claim)
    }

    /// **强制**把写租约转给 `owner`，无视当前持有者（用户在只读横幅上显式点「抢回」）。
    ///
    /// 返回被顶掉的前任持有者（仅当它是**另一个**实例且租约仍在有效期内）。
    /// 前任不另行通知：它的续租线程下一轮（≤10s）拿到 409 会经 `report_claim_lost`
    /// 自行降为只读，写入也会立即被 `ensure_may_write` / WS 入站闸门拒绝——
    /// 复用既有丢租语义，不新开通道。
    pub(crate) fn force_claim_session(
        &self,
        session_id: &str,
        owner: &str,
        ttl_ms: Option<u64>,
    ) -> Option<String> {
        let ttl = ttl_ms
            .unwrap_or(CLAIM_TTL_DEFAULT_MS)
            .clamp(CLAIM_TTL_MIN_MS, CLAIM_TTL_MAX_MS);
        let now = Instant::now();
        let claim = SessionClaim {
            owner: owner.to_string(),
            expires_at: now + Duration::from_millis(ttl),
        };
        self.inner
            .session_claims
            .write()
            .insert(session_id.to_string(), claim)
            .filter(|previous| previous.is_live(now) && previous.owner != owner)
            .map(|previous| previous.owner)
    }

    /// 释放租约。只有持有者能释放；过期租约任何人都可以清掉。
    pub(crate) fn release_session_claim(&self, session_id: &str, owner: &str) -> bool {
        let now = Instant::now();
        let mut claims = self.inner.session_claims.write();
        match claims.get(session_id) {
            Some(existing) if existing.owner == owner || !existing.is_live(now) => {
                claims.remove(session_id);
                true
            }
            Some(_) => false,
            None => true,
        }
    }

    /// 当前**仍在有效期内**的持有者。过期租约视为无人持有。
    pub(crate) fn session_claim_owner(&self, session_id: &str) -> Option<String> {
        let now = Instant::now();
        self.inner
            .session_claims
            .read()
            .get(session_id)
            .filter(|claim| claim.is_live(now))
            .map(|claim| claim.owner.clone())
    }

    /// 判断某调用方是否可以写这条会话。
    ///
    /// 无有效租约 → 放行（向后兼容，见 `session_claims` 注释）。
    /// 有租约 → 只有持有者能写；匿名调用方一律拒绝。
    pub(crate) fn may_write_session(&self, session_id: &str, caller: Option<&str>) -> bool {
        match self.session_claim_owner(session_id) {
            None => true,
            Some(owner) => caller == Some(owner.as_str()),
        }
    }

    /// 会话结束时丢弃租约，避免 map 随会话数无限增长。
    pub(crate) fn forget_session_claim(&self, session_id: &str) {
        self.inner.session_claims.write().remove(session_id);
    }

    /// 清理已过期的租约项。读路径不写锁，所以由 claim/list 这类低频写路径顺带调用，
    /// 避免租约表随着"曾被 claim 过但早已过期"的会话无界增长（docs/61 评审 #4）。
    pub(crate) fn prune_expired_claims(&self) {
        let now = Instant::now();
        self.inner
            .session_claims
            .write()
            .retain(|_, claim| claim.is_live(now));
    }

    /// 全部仍在有效期内的租约。过期项不返回（也不在这里清理——读路径不写锁）。
    pub(crate) fn live_session_claims(&self) -> HashMap<String, String> {
        let now = Instant::now();
        self.inner
            .session_claims
            .read()
            .iter()
            .filter(|(_, claim)| claim.is_live(now))
            .map(|(session_id, claim)| (session_id.clone(), claim.owner.clone()))
            .collect()
    }

    fn register_desktop_client(&self, instance: Option<String>) -> Option<DesktopClientGuard> {
        let mut admission = self.inner.admission.lock();
        if admission.stopping {
            return None;
        }
        admission.desktops.push(instance.clone());
        Some(DesktopClientGuard {
            config: self.clone(),
            instance,
        })
    }

    /// Register daemon-hosted work that an idle shutdown must not interrupt.
    /// Probes must be non-blocking and should report busy when unsure.
    pub(crate) fn add_busy_probe(&self, probe: BusyProbe) {
        self.inner.busy_probes.lock().push(probe);
    }

    /// Admission for non-PTY work hosted by this process; shared with the ACP,
    /// bot mesh and automation services.
    pub(crate) fn hosted_work(&self) -> HostedWork {
        self.inner.hosted_work.clone()
    }

    fn begin_create(&self) -> Result<CreateGuard, AppError> {
        let mut admission = self.inner.admission.lock();
        if admission.stopping {
            return Err(AppError::coded(
                "DAEMON_STOPPING",
                "Terminal daemon is shutting down",
            ));
        }
        admission.creating += 1;
        Ok(CreateGuard(self.clone()))
    }

    /// Keep the last registry check and the decision to stop in the same critical
    /// section as both PTY admission paths and desktop control upgrades.
    pub(crate) fn shutdown_if_idle(&self, caller: Option<&str>) -> bool {
        let mut admission = self.inner.admission.lock();
        if admission.stopping || admission.creating != 0 {
            return false;
        }
        match admission.desktops.as_slice() {
            [] => {}
            [Some(id)] if Some(id.as_str()) == caller => {}
            _ => return false,
        }
        // Unlike the informational status endpoint, a failed read is never idle.
        if !matches!(self.terminal_backend().get_all_status(), Ok(sessions) if sessions.is_empty())
        {
            return false;
        }
        // An upgrade or self-check must not stop a daemon-hosted ACP, bot or
        // automation turn (main.rs cleans those up on exit). The probes run
        // under the admission lock for that work: a new message or turn is
        // either counted here or refused as HOST_STOPPING, never lost.
        let probes = self.inner.busy_probes.lock();
        if !self
            .inner
            .hosted_work
            .stop_if_idle(|| !probes.iter().any(|probe| probe()))
        {
            return false;
        }
        drop(probes);
        admission.stopping = true;
        drop(admission);
        self.inner.shutdown_tx.send_replace(true);
        true
    }

    /// 路线 B 的 control 协议状态（UI 提供者、outbox、快照）。
    pub fn orchestrator(&self) -> &Arc<OrchestratorControl> {
        &self.inner.orchestrator
    }

    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.inner.shutdown_tx.subscribe()
    }

    pub(crate) fn request_shutdown(&self) {
        self.inner.admission.lock().stopping = true;
        self.inner.shutdown_tx.send_replace(true);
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

pub(crate) type BusyProbe = Arc<dyn Fn() -> bool + Send + Sync>;
use cc_panes_core::services::hosted_work::HostedWork;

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

#[derive(Default)]
struct SettingsReloadGate {
    service: Option<Arc<SettingsService>>,
    last_reload_at: Option<Instant>,
    /// 上次重读时 config.toml 的 (mtime, 长度)。文件变了就不受 2 s 限频约束。
    last_stamp: Option<(SystemTime, u64)>,
}

/// config.toml 的变更戳；读不到元数据时 `None`（按「没变」处理，交给时间窗）。
fn config_stamp(path: &FsPath) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// 一条会话写权限租约。
#[derive(Debug, Clone)]
pub(crate) struct SessionClaim {
    owner: String,
    expires_at: Instant,
}

impl SessionClaim {
    fn is_live(&self, now: Instant) -> bool {
        self.expires_at > now
    }
}

/// 租约 TTL 边界：太短会让一次 GC 停顿就丢掉写权限，太长会让崩溃的实例长期占着会话。
const CLAIM_TTL_DEFAULT_MS: u64 = 30_000;
const CLAIM_TTL_MIN_MS: u64 = 5_000;
const CLAIM_TTL_MAX_MS: u64 = 300_000;
/// 调用方声明自身实例身份的请求头。缺失 = 匿名客户端（旧版本）。
const INSTANCE_HEADER: &str = "x-cc-panes-instance";

#[derive(Default)]
struct Admission {
    stopping: bool,
    creating: usize,
    // One entry per control socket, including anonymous legacy desktops.
    desktops: Vec<Option<String>>,
}

struct CreateGuard(DaemonConfig);

impl Drop for CreateGuard {
    fn drop(&mut self) {
        self.0.inner.admission.lock().creating -= 1;
    }
}

struct DesktopClientGuard {
    config: DaemonConfig,
    instance: Option<String>,
}

impl Drop for DesktopClientGuard {
    fn drop(&mut self) {
        let mut admission = self.config.inner.admission.lock();
        if let Some(index) = admission
            .desktops
            .iter()
            .position(|id| id == &self.instance)
        {
            admission.desktops.swap_remove(index);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub status: String,
    pub version: String,
    #[serde(default)]
    pub binary_sha256: Option<String>,
    pub pid: u32,
    pub addr: String,
    pub started_at: u64,
    pub session_count: usize,
    /// 旧 daemon 响应无此字段时反序列化为 0（serde default）
    #[serde(default)]
    pub desktop_client_count: usize,
    /// 本 daemon 是否支持会话写权限租约（docs/61 阶段 2）。
    /// 旧 daemon 没有这个字段，客户端 deserialize 成 None → 视为不支持，
    /// 据此禁用自动接管（评审 #11：404 只保证"不报错"，不等于有互斥）。
    pub claims_supported: bool,
    /// 保持唤醒状态；旧 daemon 无此字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_awake: Option<KeepAwakeStatus>,
    /// daemon 能力（docs/123 §4.1）。本版本起声明 `orchestrator_host_v1`。
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// 编排宿主状态（docs/123 §3.7）；旧 daemon 无此字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<DaemonOrchestratorStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub pid: u32,
    pub started_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShutdownResponse {
    pub accepted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonManifest {
    pub addr: String,
    pub token: String,
    pub pid: u32,
    pub started_at: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    #[serde(flatten)]
    pub core: PartialCreateSessionRequest,
    pub cwd: Option<String>,
    /// app 的 Tauri 资源目录（docs/110 批 1）：daemon 进程自己拿不到，可移植技能提示词与
    /// 托管 Pi 技能发布都依赖它。
    #[serde(default)]
    pub sidecar_resource_dir: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialCreateSessionRequest {
    pub launch_id: Option<String>,
    pub project_path: Option<String>,
    #[serde(default)]
    pub launch_cwd: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub workspace_name: Option<String>,
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub provider_selection: LaunchProviderSelection,
    pub launch_profile_id: Option<String>,
    pub workspace_path: Option<String>,
    pub workspace_snapshot_id: Option<String>,
    pub origin_layout_id: Option<String>,
    pub origin_tab_id: Option<String>,
    pub origin_terminal_pane_id: Option<String>,
    pub expected_saved_session_id: Option<String>,
    #[serde(default)]
    pub launch_claude: bool,
    /// 严格解析：未知 id 报错，不回落到 Claude（见 core `deserialize_live_cli_tool`）。
    #[serde(
        default,
        deserialize_with = "cc_panes_core::models::deserialize_live_cli_tool"
    )]
    pub cli_tool: CliTool,
    pub resume_id: Option<String>,
    #[serde(default)]
    pub skip_mcp: bool,
    pub append_system_prompt: Option<String>,
    #[serde(default, alias = "prompt")]
    pub initial_prompt: Option<String>,
    #[serde(default)]
    pub yolo_mode: Option<bool>,
    #[serde(default)]
    pub adapter_options: Option<HashMap<String, serde_json::Value>>,
    #[serde(default)]
    pub extra_env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub ssh: Option<SshConnectionInfo>,
    #[serde(default)]
    pub wsl: Option<WslLaunchInfo>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionResponse {
    pub session_id: String,
    #[serde(default)]
    pub reused_existing: bool,
    #[serde(default)]
    pub resolved_model_id: Option<String>,
    #[serde(default)]
    pub resolved_account_id: Option<String>,
    /// 实际用的供应商，和 `resolved_account_id` 成对。
    #[serde(default)]
    pub resolved_provider_id: Option<String>,
}

#[derive(Deserialize)]
pub struct ResizeRequest {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteRequest {
    pub data: String,
    /// `"system"` = 前端代答的终端查询回复（CPR / DA / OSC 颜色）。缺省视为用户输入。
    /// 两者待遇相反：回显开着时按键**应该**回显，代答回复必须抑制。
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitRequest {
    pub text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySshPasswordRequest {
    pub machine_id: String,
    pub password: String,
}

/// 桌面主程序读好的供应商密钥（钥匙串条目名 → 明文）。只进 daemon 内存。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemporaryProviderSecretsRequest {
    pub entries: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputQuery {
    pub lines: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookStatusRequest {
    pub status: SessionStatus,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindByLaunchResponse {
    pub session_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimRequest {
    /// 申请方实例身份。也可以走 `X-CC-Panes-Instance` 头。
    #[serde(default)]
    pub app_instance_id: Option<String>,
    /// 租约时长，缺省 30s，服务端 clamp 到 [5s, 300s]
    #[serde(default)]
    pub ttl_ms: Option<u64>,
    /// 强制抢占：无视现持有者直接转移写租约。字段可缺失（旧客户端 = false）。
    ///
    /// 兼容：旧 daemon 不认识此字段会静默忽略、按普通 claim 裁决——被他人持有时回 409。
    /// 新 daemon 对 force 请求**永不回 409**，所以客户端把「force 请求得到 409」判为
    /// daemon 不支持强制抢占（`FORCE_CLAIM_UNSUPPORTED`），而不是误报成功。
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClaimResponse {
    pub session_id: String,
    pub owner: String,
    pub granted: bool,
    /// 仅 force 请求回填：被顶掉的前任持有者（无人持有/过期/本就是自己 = None）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_owner: Option<String>,
    /// 仅 force 请求回填 `true`，证明 daemon 认识并执行了 force（旧 daemon 不会有此字段）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forced: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WsQuery {
    pub token: Option<String>,
    /// 订阅方实例身份（可缺失=匿名旧客户端）。决定这条连接能不能写。
    pub instance_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlWsQuery {
    pub token: Option<String>,
    /// 客户端类型：desktop（默认，计入 desktopClientCount）/ web（不计入）
    pub kind: Option<String>,
    /// 订阅方实例身份（与 per-session WS 的 instanceId 同源）。hidden 闸门
    /// 按它把本连接的上报关联到该实例的全部会话订阅；缺失=旧客户端，
    /// 上报无法关联（闸门对其不生效）。
    pub instance_id: Option<String>,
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

pub fn generate_token() -> String {
    let mut bytes = [0_u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn write_manifest(runtime_dir: &FsPath, config: &DaemonConfig) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join(MANIFEST_FILE);
    let manifest = DaemonManifest {
        addr: config.addr().to_string(),
        token: config.token().to_string(),
        pid: std::process::id(),
        started_at: config.inner.started_at,
    };
    let data = serde_json::to_vec_pretty(&manifest)?;
    atomic_file::write_atomic(&path, data)?;
    Ok(path)
}

pub fn read_manifest(runtime_dir: &FsPath) -> Option<DaemonManifest> {
    let content = std::fs::read(runtime_dir.join(MANIFEST_FILE)).ok()?;
    serde_json::from_slice(&content).ok()
}

async fn health(State(config): State<DaemonConfig>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        service: "cc-panes-daemon".to_string(),
        pid: std::process::id(),
        started_at: config.inner.started_at,
    })
}

async fn status(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<DaemonStatus>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    Ok(Json(config.status()))
}

async fn shutdown_if_idle(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<ShutdownResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let accepted = config.shutdown_if_idle(caller_instance(&headers).as_deref());
    Ok(Json(ShutdownResponse { accepted }))
}

fn stopping() -> (StatusCode, Json<serde_json::Value>) {
    json_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "DAEMON_STOPPING",
        "Terminal daemon is shutting down",
    )
}

async fn shutdown(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<ShutdownResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config.request_shutdown();
    Ok(Json(ShutdownResponse { accepted: true }))
}

async fn set_temporary_ssh_password(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(req): Json<TemporarySshPasswordRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let machine_id = req.machine_id.trim();
    if machine_id.is_empty() || machine_id.len() > 256 {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_MACHINE_ID",
            "machineId must contain between 1 and 256 bytes",
        ));
    }
    if req.password.is_empty() || req.password.len() > 16 * 1024 {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_SSH_PASSWORD",
            "password must contain between 1 and 16384 bytes",
        ));
    }
    config
        .inner
        .ssh_credential_service
        .store_temporary_password(machine_id, &req.password);
    Ok(StatusCode::NO_CONTENT)
}

async fn set_temporary_provider_secrets(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(req): Json<TemporaryProviderSecretsRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let valid = req.entries.len() <= 256
        && req.entries.iter().all(|(key, value)| {
            !key.trim().is_empty() && key.len() <= 1024 && value.len() <= 256 * 1024
        });
    if !valid {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_PROVIDER_SECRETS",
            "entries must contain at most 256 named values",
        ));
    }
    let Some(store) = config.inner.provider_secrets.lock().clone() else {
        return Err(json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "PROVIDER_SECRETS_UNAVAILABLE",
            "this daemon has no provider secret store",
        ));
    };
    store.set_temporary(req.entries);
    Ok(StatusCode::NO_CONTENT)
}

fn normalized_resume_id(value: Option<&str>) -> Option<&str> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "new")
}

fn request_runtime_kind(request: &CoreCreateSessionRequest) -> &'static str {
    if request.ssh.is_some() {
        "ssh"
    } else if request.wsl.is_some() {
        "wsl"
    } else {
        "local"
    }
}

fn restore_identity_matches(
    request: &CoreCreateSessionRequest,
    provenance: &TerminalSessionProvenance,
) -> bool {
    project_paths_equivalent(&request.project_path, &provenance.project_path)
        && request_runtime_kind(request) == provenance.runtime_kind
        && request.effective_cli_tool().as_id() == provenance.cli_tool
        && normalized_resume_id(request.resume_id.as_deref())
            == normalized_resume_id(provenance.resume_id.as_deref())
}

fn reuse_expected_session(
    config: &DaemonConfig,
    request: &CoreCreateSessionRequest,
    owner: Option<&str>,
) -> Result<Option<String>, (StatusCode, Json<serde_json::Value>)> {
    let Some(expected_session_id) = request.expected_saved_session_id.as_deref() else {
        return Ok(None);
    };
    let direct_status = config
        .terminal_backend()
        .get_session_status(expected_session_id)
        .map_err(internal_error)?;
    let session_id = if direct_status.is_some_and(|status| status.status != SessionStatus::Exited) {
        expected_session_id.to_string()
    } else {
        let replacement = config
            .inner
            .restore_replacements
            .read()
            .get(expected_session_id)
            .cloned();
        let Some(replacement) = replacement else {
            return Ok(None);
        };
        let replacement_status = config
            .terminal_backend()
            .get_session_status(&replacement)
            .map_err(internal_error)?;
        if !replacement_status.is_some_and(|status| status.status != SessionStatus::Exited) {
            config
                .inner
                .restore_replacements
                .write()
                .remove(expected_session_id);
            return Ok(None);
        }
        replacement
    };

    let owner = owner.ok_or_else(|| {
        json_error(
            StatusCode::CONFLICT,
            "RESTORE_OWNER_MISSING",
            "live expected session requires an instance identity",
        )
    })?;
    let provenance = config
        .inner
        .session_provenance
        .read()
        .get(&session_id)
        .cloned()
        .ok_or_else(|| {
            json_error(
                StatusCode::CONFLICT,
                "RESTORE_PROVENANCE_MISSING",
                "live expected session has no immutable provenance",
            )
        })?;
    if !restore_identity_matches(request, &provenance) {
        return Err(json_error(
            StatusCode::CONFLICT,
            "RESTORE_IDENTITY_MISMATCH",
            "live expected session does not match the restore request",
        ));
    }
    config
        .try_claim_session(&session_id, owner, None)
        .map_err(|existing| {
            json_error(
                StatusCode::CONFLICT,
                "SESSION_CLAIMED",
                format!("expected session is already claimed by {existing}"),
            )
        })?;
    config.touch_session(&session_id);
    Ok(Some(session_id))
}

async fn terminal_io<T: Send + 'static>(
    operation: impl FnOnce() -> cc_panes_core::utils::AppResult<T> + Send + 'static,
) -> cc_panes_core::utils::AppResult<T> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

async fn create_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<CreateSessionResponse>), (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let creation = config.begin_create().map_err(|_| stopping())?;
    if req.core.ssh.is_some() && req.core.wsl.is_some() {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "INVALID_LAUNCH_OPTIONS",
            "SSH and WSL launch options cannot be combined",
        ));
    }
    // app 刚保存的性能/终端设置要对这条新会话生效；限频 2 s，批量恢复不会狂读文件。
    config.reload_settings_if_due();
    if let Some(resource_dir) = req.sidecar_resource_dir.as_deref() {
        let path = std::path::Path::new(resource_dir);
        if !cc_panes_core::services::sidecar_resource::remember_process_resource_dir(path) {
            tracing::warn!(
                resource_dir,
                "create_session: ignoring invalid sidecar resource dir"
            );
        }
    }

    let project_path = req
        .core
        .project_path
        .or(req.cwd)
        .unwrap_or_else(|| config.default_cwd().to_string());
    let provenance_project_path = project_path.clone();
    let provenance_runtime_kind = if req.core.ssh.is_some() {
        "ssh"
    } else if req.core.wsl.is_some() {
        "wsl"
    } else {
        "local"
    }
    .to_string();
    let provenance_cli_tool = req.core.cli_tool.as_id().to_string();
    let provenance_resume_id = req.core.resume_id.clone();
    let provenance_origin_layout_id = req.core.origin_layout_id.clone();
    // 兜底收口：任何创建路径都不能让会话生下来就没有出生锚点。缺锚点的会话在恢复期
    // 被身份核对拦下且**永远补不回来**——`save_provenance` 是 ON CONFLICT DO NOTHING，
    // 而 `list_sessions_missing_provenance` 只找整行缺失，NULL 锚点行不算「缺失」。
    // 调用方传了就用调用方的（那是前端会真正采用的 id），没传就在这里补一组。
    // 这里是唯一必经之路，新增创建路径不可能再漏。
    let fallback_anchors = mint_birth_anchors();
    let origin_tab_id = req
        .core
        .origin_tab_id
        .clone()
        .or(Some(fallback_anchors.tab_id));
    let origin_terminal_pane_id = req
        .core
        .origin_terminal_pane_id
        .clone()
        .or(Some(fallback_anchors.terminal_pane_id));
    let provenance_origin_tab_id = origin_tab_id.clone();
    let provenance_origin_terminal_pane_id = origin_terminal_pane_id.clone();
    let owner = caller_instance(&headers);
    let core_request = normalize_session_request_for_current_host(CoreCreateSessionRequest {
        launch_id: req.core.launch_id,
        launch_cwd: req.core.launch_cwd,
        project_path,
        cols: req.core.cols.unwrap_or(120),
        rows: req.core.rows.unwrap_or(30),
        workspace_name: req.core.workspace_name,
        provider_id: req.core.provider_id,
        provider_account_id: req.core.provider_account_id,
        model_id: req.core.model_id,
        provider_selection: req.core.provider_selection,
        launch_profile_id: req.core.launch_profile_id,
        workspace_path: req.core.workspace_path,
        workspace_snapshot_id: req.core.workspace_snapshot_id,
        origin_layout_id: req.core.origin_layout_id,
        origin_tab_id,
        origin_terminal_pane_id,
        expected_saved_session_id: req.core.expected_saved_session_id,
        launch_claude: req.core.launch_claude,
        cli_tool: req.core.cli_tool,
        resume_id: req.core.resume_id,
        skip_mcp: req.core.skip_mcp,
        append_system_prompt: req.core.append_system_prompt,
        initial_prompt: req.core.initial_prompt,
        yolo_mode: req.core.yolo_mode,
        adapter_options: req.core.adapter_options,
        extra_env: req.core.extra_env,
        ssh: req.core.ssh,
        wsl: req.core.wsl,
    });
    // Only requests restoring the same old session serialize across slow preparation.
    let restore_lock = core_request
        .expected_saved_session_id
        .as_deref()
        .map(|id| config.restore_creation_lock(id));
    let _restore_guard = match restore_lock {
        Some(lock) => Some(lock.lock_owned().await),
        None => None,
    };
    {
        let _visibility = config.inner.session_visibility.write().await;
        if let Some(session_id) = reuse_expected_session(&config, &core_request, owner.as_deref())?
        {
            return Ok((
                StatusCode::CREATED,
                Json(CreateSessionResponse {
                    session_id,
                    reused_existing: true,
                    resolved_model_id: None,
                    resolved_account_id: None,
                    resolved_provider_id: None,
                }),
            ));
        }
    }
    let expected_saved_session_id = core_request.expected_saved_session_id.clone();
    // create_session 里 WSL 冷启动 + 探活 + spawn_pty 是同步阻塞操作，
    // 挪到 blocking 线程池，避免慢请求占死 tokio worker。
    let launch_id = core_request.launch_id.clone();
    let runtime_kind = provenance_runtime_kind.clone();
    let backend = config.terminal_backend_arc();
    let publication_config = config.clone();
    let publication_cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_for_publication = publication_cancelled.clone();
    let provenance = TerminalSessionProvenance {
        session_id: String::new(),
        daemon_generation: config.inner.started_at,
        birth_nonce: generate_token(),
        origin_instance_id: owner.clone(),
        origin_layout_id: provenance_origin_layout_id,
        origin_tab_id: provenance_origin_tab_id,
        origin_terminal_pane_id: provenance_origin_terminal_pane_id,
        project_path: provenance_project_path,
        runtime_kind: provenance_runtime_kind,
        cli_tool: provenance_cli_tool,
        resume_id: provenance_resume_id,
        created_at_ms: current_epoch_millis(),
    };
    let publisher = move |session_id: &str,
                          register: &mut dyn FnMut() -> anyhow::Result<()>|
          -> anyhow::Result<()> {
        let _visibility = publication_config.inner.session_visibility.blocking_write();
        if cancelled_for_publication.load(Ordering::Acquire) {
            anyhow::bail!("Terminal launch cancelled before publication");
        }
        if !publication_config.may_write_session(session_id, owner.as_deref()) {
            anyhow::bail!("Session is already claimed");
        }
        register()?;
        if let Some(owner) = owner.as_deref() {
            publication_config
                .try_claim_session(session_id, owner, None)
                .map_err(|existing| anyhow::anyhow!("Session is already claimed by {existing}"))?;
        }
        let mut evidence = provenance.clone();
        evidence.session_id = session_id.to_owned();
        publication_config
            .inner
            .session_provenance
            .write()
            .insert(session_id.to_owned(), evidence);
        if let Some(expected) = expected_saved_session_id.as_ref() {
            publication_config
                .inner
                .restore_replacements
                .write()
                .insert(expected.clone(), session_id.to_owned());
        }
        publication_config.touch_session(session_id);
        Ok(())
    };
    let mut create_task = tokio::task::spawn_blocking(move || {
        // The blocking launch can outlive an HTTP timeout or disconnected caller.
        let _creation = creation;
        backend.create_session_published(core_request, &publisher)
    });
    let outcome = match tokio::time::timeout(DAEMON_CREATE_DEADLINE, &mut create_task).await {
        Ok(result) => result
            .map_err(|error| {
                json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "JOIN_ERROR",
                    error.to_string(),
                )
            })?
            .map_err(app_error)?,
        Err(_) => {
            publication_cancelled.store(true, Ordering::Release);
            let late_backend = config.terminal_backend_arc();
            tokio::spawn(async move {
                if let Ok(Ok(outcome)) = create_task.await {
                    let _ = tokio::task::spawn_blocking(move || {
                        late_backend
                            .kill_with_reason(&outcome.session_id, KillReason::LaunchTimeout)
                    })
                    .await;
                }
            });
            if let Some(launch_id) = launch_id.clone() {
                let cancel_backend = config.terminal_backend_arc();
                tokio::spawn(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        cancel_backend.cancel_launch(&launch_id)
                    })
                    .await;
                });
            }
            return Err(json_error_with_params(
                StatusCode::GATEWAY_TIMEOUT,
                "LAUNCH_TIMEOUT",
                format!(
                    "Terminal launch exceeded {}ms",
                    DAEMON_CREATE_DEADLINE.as_millis()
                ),
                serde_json::json!({
                    "launchId": launch_id,
                    "runtime": runtime_kind,
                    "stage": "backend.create_session",
                    "timeoutMs": DAEMON_CREATE_DEADLINE.as_millis().to_string(),
                }),
            ));
        }
    };
    let session_id = outcome.session_id;
    let resolved_model_id = outcome.resolved_model_id;
    let resolved_account_id = outcome.resolved_account_id;
    let resolved_provider_id = outcome.resolved_provider_id;
    Ok((
        StatusCode::CREATED,
        Json(CreateSessionResponse {
            session_id,
            reused_existing: false,
            resolved_model_id,
            resolved_account_id,
            resolved_provider_id,
        }),
    ))
}

async fn cancel_launch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(launch_id): Path<String>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let backend = config.terminal_backend_arc();
    tokio::task::spawn_blocking(move || backend.cancel_launch(&launch_id))
        .await
        .map_err(|error| {
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "JOIN_ERROR",
                error.to_string(),
            )
        })?
        .map_err(internal_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_sessions(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<Vec<SessionStatusInfo>>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let statuses = config
        .terminal_backend()
        .get_all_status()
        .map_err(internal_error)?;
    Ok(Json(statuses))
}

async fn get_terminal_flow_diagnostics(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<Option<cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics>>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    Ok(Json(
        config.terminal_backend().get_terminal_flow_diagnostics(&id),
    ))
}

/// 脱敏网关的会话统计（docs/117）。不经网关的会话返回 `null`；旧 daemon 无此路由（404）。
async fn get_redaction_stats(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<Option<cc_panes_core::services::redact_gateway::RedactionStats>>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    Ok(Json(config.terminal_backend().get_redaction_stats(&id)))
}

/// 启动前预检（docs/117）：立刻重读设置，回答「开关是否已开」。app 据此确认 daemon
/// 不会拿旧值直连；旧 daemon 没有这条路由（404），app 会拒绝启动。
async fn prepare_redact_gateway(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let enabled = config
        .force_reload_settings()
        .is_some_and(|settings| settings.get_settings().privacy.redact_gateway);
    Ok(Json(serde_json::json!({
        "supported": true,
        "enabled": enabled,
        "running": cc_panes_core::services::redact_gateway::RedactGateway::global().is_running(),
    })))
}

async fn get_session_status(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<SessionStatusInfo>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    config.touch_session(&id);
    let status = config
        .terminal_backend()
        .get_session_status(&id)
        .map_err(internal_error)?;
    status
        .map(Json)
        .ok_or_else(|| not_found("Session not found"))
}

async fn find_session_by_launch(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(launch_id): Path<String>,
) -> Result<Json<FindByLaunchResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let session_id = config
        .terminal_backend()
        .find_session_id_by_launch_id(&launch_id)
        .map_err(internal_error)?;
    session_id
        .map(|session_id| Json(FindByLaunchResponse { session_id }))
        .ok_or_else(|| not_found("No session for launch id"))
}

async fn hook_status(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<HookStatusRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config
        .terminal_backend()
        .apply_hook_status(&id, req.status)
        .map_err(internal_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// 对运行中的会话重新下发资源策略（0.12.22 资源管理器三态）。
/// 会话不存在 → 结构化 404（客户端据 code 区分"会话没了"与"daemon 太旧没路由"）。
async fn set_resource_policy(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(policy): Json<SessionResourcePolicy>,
) -> Result<Json<ResourcePolicyStatus>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let backend = config.terminal_backend_arc();
    let status = terminal_io(move || backend.set_resource_policy(&id, policy))
        .await
        .map_err(app_error)?;
    Ok(Json(status))
}

/// 树内存回落后清 Job 内存越线告警（0.12.22 W5）。app 侧的采样器 / 资源管理器判定回落，
/// 告警与水位却在 daemon 进程里，所以要一条路由。回 `{"cleared":bool}`。
async fn clear_job_memory_warning(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let backend = config.terminal_backend_arc();
    let cleared = terminal_io(move || backend.clear_job_memory_warning(&id))
        .await
        .map_err(app_error)?;
    Ok(Json(serde_json::json!({ "cleared": cleared })))
}

async fn resize_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ResizeRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    config.touch_session(&id);
    drop(_visibility);
    terminal_io(move || config.terminal_backend().resize(&id, req.cols, req.rows))
        .await
        .map_err(not_found_from_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// 读取调用方声明的实例身份。缺失即匿名（旧版客户端）。
pub(crate) fn caller_instance(headers: &HeaderMap) -> Option<String> {
    headers
        .get(INSTANCE_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 写入类操作的租约闸门。无租约放行，有租约只放持有者。
fn ensure_may_write(
    config: &DaemonConfig,
    session_id: &str,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let caller = caller_instance(headers);
    if config.may_write_session(session_id, caller.as_deref()) {
        return Ok(());
    }
    let owner = config.session_claim_owner(session_id).unwrap_or_default();
    Err((
        StatusCode::CONFLICT,
        Json(serde_json::json!({
            "code": "SESSION_CLAIMED",
            "message": format!("session is claimed by another instance: {owner}"),
            "owner": owner,
        })),
    ))
}

/// 当前所有**仍在有效期内**的写权限租约：sessionId → ownerInstanceId。
/// 前端据此判断某条无主会话是否已被别的实例持有，从而不去提供接管。
async fn list_session_claims(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<HashMap<String, String>>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    config.prune_expired_claims();
    Ok(Json(config.live_session_claims()))
}

async fn get_adoption_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
) -> Result<Json<TerminalAdoptionSnapshot>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let sessions = config
        .terminal_backend()
        .get_all_status()
        .map_err(internal_error)?;
    let live_ids: std::collections::HashSet<&str> = sessions
        .iter()
        .filter(|status| !status.status.is_terminal())
        .map(|status| status.session_id.as_str())
        .collect();
    config.prune_expired_claims();
    config
        .inner
        .session_claims
        .write()
        .retain(|session_id, _| live_ids.contains(session_id.as_str()));
    config
        .inner
        .session_provenance
        .write()
        .retain(|session_id, _| live_ids.contains(session_id.as_str()));
    Ok(Json(TerminalAdoptionSnapshot {
        claims_supported: true,
        daemon_generation: Some(config.inner.started_at),
        owner_instance_id: caller_instance(&headers),
        captured_at_ms: current_epoch_millis(),
        complete: true,
        sessions,
        claims: config.live_session_claims(),
        provenance: config.inner.session_provenance.read().clone(),
    }))
}

async fn get_session_provenance(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<TerminalSessionProvenance>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    config
        .inner
        .session_provenance
        .read()
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or_else(|| not_found("Session provenance not found"))
}

async fn claim_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ClaimRequest>,
) -> Result<Json<ClaimResponse>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let owner = req
        .app_instance_id
        .or_else(|| caller_instance(&headers))
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            json_error(
                StatusCode::BAD_REQUEST,
                "MISSING_INSTANCE_ID",
                "appInstanceId is required to claim a session",
            )
        })?;

    // 只允许对真实存在的活会话 claim（docs/61 评审 #4）：否则调用方可以往
    // 任意字符串上占坑，租约表被垃圾项撑大，且掩盖会话已消失的事实。
    match config.terminal_backend().get_session_status(&id) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Err(json_error(
                StatusCode::NOT_FOUND,
                "SESSION_NOT_FOUND",
                "cannot claim a session that does not exist",
            ));
        }
        Err(error) => return Err(internal_error(error)),
    }
    config.prune_expired_claims();

    if req.force {
        let previous_owner = config.force_claim_session(&id, &owner, req.ttl_ms);
        if let Some(previous) = previous_owner.as_deref() {
            tracing::warn!(
                session_id = %id,
                previous_owner = %previous,
                new_owner = %owner,
                "session write claim force-transferred; previous owner drops to read-only on next renewal"
            );
        }
        config.touch_session(&id);
        return Ok(Json(ClaimResponse {
            session_id: id,
            owner,
            granted: true,
            previous_owner,
            forced: true,
        }));
    }

    match config.try_claim_session(&id, &owner, req.ttl_ms) {
        Ok(_) => {
            config.touch_session(&id);
            Ok(Json(ClaimResponse {
                session_id: id,
                owner,
                granted: true,
                previous_owner: None,
                forced: false,
            }))
        }
        Err(existing_owner) => Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "code": "SESSION_CLAIMED",
                "message": format!("session is claimed by another instance: {existing_owner}"),
                "owner": existing_owner,
            })),
        )),
    }
}

async fn release_session_claim(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ClaimRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    let owner = req
        .app_instance_id
        .or_else(|| caller_instance(&headers))
        .unwrap_or_default();
    if config.release_session_claim(&id, &owner) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(json_error(
            StatusCode::CONFLICT,
            "SESSION_CLAIMED",
            "session is claimed by another instance",
        ))
    }
}

async fn write_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<WriteRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    tracing::debug!(
        session_id = %id,
        input = %summarize_terminal_input(&req.data),
        "terminal-input.trace daemon.write_session"
    );
    config.touch_session(&id);
    drop(_visibility);
    terminal_io(move || {
        let backend = config.terminal_backend();
        if req.source.as_deref() == Some("system") {
            backend.write_reply(&id, &req.data)
        } else {
            backend.write(&id, &req.data)
        }
    })
    .await
    .map_err(not_found_from_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn submit_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<SubmitRequest>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    config.touch_session(&id);
    drop(_visibility);
    terminal_io(move || {
        config
            .terminal_backend()
            .submit_text_to_session(&id, &req.text)
    })
    .await
    .map_err(not_found_from_error)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_session_output(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<OutputQuery>,
) -> Result<Json<SessionOutput>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config.touch_session(&id);
    let output = terminal_io(move || {
        config
            .terminal_backend()
            .get_session_output(&id, query.lines.unwrap_or(0))
    })
    .await
    .map_err(not_found_from_error)?;
    Ok(Json(output))
}

async fn get_session_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<TerminalReplaySnapshot>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    config.touch_session(&id);
    let snapshot = terminal_io(move || config.terminal_backend().get_session_replay_snapshot(&id))
        .await
        .map_err(internal_error)?
        .ok_or_else(|| not_found("Session not found"))?;
    Ok(Json(snapshot))
}

/// checkpoint+delta 结构化恢复快照（M3b-3）。无照片/失效照片时 checkpoint
/// 为 null、delta 为全窗口——前端消费方只有一个形状。
async fn get_session_recovery_snapshot(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<
    Json<cc_panes_core::models::TerminalRecoverySnapshot>,
    (StatusCode, Json<serde_json::Value>),
> {
    authorize(&headers, config.token())?;
    config.touch_session(&id);
    let snapshot =
        terminal_io(move || config.terminal_backend().get_session_recovery_snapshot(&id))
            .await
            .map_err(internal_error)?
            .ok_or_else(|| not_found("Session not found"))?;
    Ok(Json(snapshot))
}

/// 前端上传终端画面照片（M3b-2）。
///
/// 写权限过 ensure_may_write（照片影响所有客户端的恢复数据，只读镜像端不得
/// 污染）。拒收以 409 + 结构化 code 返回（幂等：重复上传同锚点 = STALE_ANCHOR）；
/// 会话不存在 404；旧 daemon 无此路由（app 侧 capability 探测点）。
async fn upload_session_checkpoint(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(checkpoint): Json<TerminalCheckpoint>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    ensure_may_write(&config, &id, &headers)?;
    config.touch_session(&id);
    let outcome = config
        .terminal_backend()
        .store_session_checkpoint(&id, checkpoint)
        .map_err(not_found_from_error)?;
    match outcome {
        StoreCheckpointOutcome::Accepted { anchor_seq } => Ok(Json(serde_json::json!({
            "accepted": true,
            "anchorSeq": anchor_seq,
        }))),
        rejected => {
            let code = match rejected {
                StoreCheckpointOutcome::RejectedStaleAnchor => "STALE_ANCHOR",
                StoreCheckpointOutcome::RejectedAnchorGap => "ANCHOR_GAP",
                StoreCheckpointOutcome::RejectedFutureAnchor => "FUTURE_ANCHOR",
                StoreCheckpointOutcome::RejectedEpochMismatch => "EPOCH_MISMATCH",
                StoreCheckpointOutcome::RejectedTooLarge => "TOO_LARGE",
                StoreCheckpointOutcome::Accepted { .. } => unreachable!("handled above"),
            };
            Err(json_error(
                StatusCode::CONFLICT,
                code,
                "checkpoint rejected by replay buffer",
            ))
        }
    }
}

#[derive(Deserialize)]
struct KillQuery {
    reason: Option<String>,
}

async fn kill_session(
    State(config): State<DaemonConfig>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<KillQuery>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    authorize(&headers, config.token())?;
    let _visibility = config.inner.session_visibility.read().await;
    // kill 也要过租约闸门（docs/61 评审 #4）：否则任意旧客户端都能杀掉别的实例
    // 正在使用的会话——比输入交错更严重，且不可逆。
    ensure_may_write(&config, &id, &headers)?;
    let reason = KillReason::parse(query.reason.as_deref());
    drop(_visibility);
    let backend = config.terminal_backend_arc();
    let kill_id = id.clone();
    terminal_io(move || backend.kill_with_reason(&kill_id, reason))
        .await
        .map_err(not_found_from_error)?;
    config.remove_session_activity(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn ws_session(
    State(config): State<DaemonConfig>,
    Path(id): Path<String>,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    let upgrade_config = config.clone();
    let _visibility = config.inner.session_visibility.read().await;
    match query.token.as_deref() {
        Some(token) if token == config.token() => {}
        _ => {
            return Err(json_error(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Invalid or missing token",
            ));
        }
    }

    // WS 订阅永远放行（只读镜像是设计允许的）；写权限在入站 input 处按租约裁决。
    let caller = query.instance_id.clone();
    Ok(ws.on_upgrade(move |socket| handle_ws(socket, id, upgrade_config, caller)))
}

/// 客户端存在性控制连接：桌面实例启动后保持一条，daemon 据此统计
/// `desktopClientCount`。同时承载没有 session WS 订阅者时的低频兜底事件。
async fn ws_control(
    State(config): State<DaemonConfig>,
    Query(query): Query<ControlWsQuery>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, (StatusCode, Json<serde_json::Value>)> {
    match query.token.as_deref() {
        Some(token) if token == config.token() => {}
        _ => {
            return Err(json_error(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Invalid or missing token",
            ));
        }
    }

    let is_desktop = query.kind.as_deref().unwrap_or("desktop") == "desktop";
    let instance_id = query.instance_id;
    // Reserve the desktop before sending 101. Failed upgrades drop the reservation.
    let desktop = if is_desktop {
        Some(
            config
                .register_desktop_client(instance_id.clone())
                .ok_or_else(stopping)?,
        )
    } else {
        None
    };
    Ok(ws.on_upgrade(move |socket| handle_control_ws(socket, config, desktop, instance_id)))
}

/// control 通道的入站消息（客户端 → daemon）。
///
/// 此前 control 是单向的（入站 Text 直接丢弃），hidden 上报需要这条
/// 上行路。旧 daemon 收到 hidden 上报会静默忽略——所以 app 侧**不能假设上报
/// 生效**，前端 512KB 积压必须继续兜底。
/// 一条已消费身份事件的 ack 键（sessionId + 消费到的 resumeId）。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityAckEntry {
    session_id: String,
    resume_id: String,
}

/// 一个会话的输出投递回执（累计 endSeq，B-5）。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutputAckEntry {
    session_id: String,
    processed_end_seq: u64,
}

/// 一个共享 MCP server 的运行中 HTTP 端点。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedMcpUrlEntry {
    name: String,
    url: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ControlInboundMessage {
    /// 声明该连接当前看不见哪些会话（全量覆盖，不是增量）。
    HiddenSessions { sessions: Vec<String> },
    /// 前端已消化到的累计 endSeq（docs/71 §9.2 B-5）。语义是"解析完**或**被
    /// 任何丢弃路径丢弃"，累计值故重复/乱序/丢失都能自愈。旧 app 不发本消息——
    /// daemon 侧 `ever_acked` 保持 false，闸门据此降级放行，行为等同回执机制之前。
    OutputAck { sessions: Vec<OutputAckEntry> },
    /// 桌面端确认已消费这些身份事件（outbox ack，docs/86 3.1）。留存条目
    /// 据此移除，app 重启后不再全量重放历史事件。旧 app 不发本消息——
    /// 留存照旧累积，行为等同 ack 机制之前。
    IdentityAck { events: Vec<IdentityAckEntry> },
    /// 共享 MCP running URL 全量表（全量覆盖）。server 子进程归 app 所有，
    /// daemon 侧 running map 恒空，只能靠推送拿到真值。
    SharedMcpUrls { servers: Vec<SharedMcpUrlEntry> },
    #[serde(other)]
    Unknown,
}

async fn handle_control_ws(
    socket: WebSocket,
    config: DaemonConfig,
    desktop: Option<DesktopClientGuard>,
    instance_id: Option<String>,
) {
    let is_desktop = desktop.is_some();
    // hidden 按连接记账。**优先用客户端自报的 instanceId**——它与该实例全部
    // per-session WS 的 instanceId 同源，闸门靠这个同源性把「control 上报的
    // hidden 集合」关联到「会话订阅」。旧客户端缺失时退回进程内计数（此时
    // 上报无法关联到任何订阅，闸门对其不生效——设计内的降级）。
    static CONTROL_CONNECTION_SEQ: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let connection_id = instance_id.unwrap_or_else(|| {
        format!(
            "ctl-{}",
            CONTROL_CONNECTION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    });
    if is_desktop {
        info!(
            desktop_client_count = config.desktop_client_count(),
            "desktop control client connected"
        );
    }

    let mut control_rx = config.ws_emitter().subscribe_control();
    // 定向可靠队列（docs/123 §4.2）：uiCall / welcome / uiCancel 只发给这条连接，
    // 满了由入队方以 DESKTOP_BUSY 报错，不经可丢的广播通道。
    let orchestrator = config.orchestrator().clone();
    let conn_id = orchestrator.providers().next_connection_id();
    let (queue, mut directed_rx) = DirectedQueue::channel(conn_id, DIRECTED_QUEUE_CAPACITY);
    let protocol_conn = ControlConnection {
        conn_id,
        is_desktop,
        queue,
    };
    orchestrator.connection_opened(&protocol_conn);
    let (mut ws_tx, mut ws_rx) = socket.split();
    loop {
        tokio::select! {
            message = control_rx.recv() => {
                let Some(message) = message else { break };
                if ws_tx.send(Message::Text(message.into())).await.is_err() {
                    break;
                }
            }
            message = directed_rx.next(orchestrator.providers()) => {
                // 本连接自己持有发送端，接收端不会先于循环关闭。已撤销 / 已过期的
                // uiCall 在 next() 里被压下，不会写上线。
                let Some(message) = message else { break };
                let frame = axum::extract::ws::Utf8Bytes::from(message);
                if ws_tx.send(Message::Text(frame.clone())).await.is_err() {
                    break;
                }
                orchestrator.notices.written(
                    protocol_conn.conn_id, frame.as_str(), orchestrator.providers(),
                );
            }
            message = ws_rx.next() => {
                let Some(Ok(message)) = message else { break };
                match message {
                    Message::Ping(payload) => {
                        if ws_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Text(text) => {
                        // 先试协议 v1（hello / uiResult / uiBusy / launchAck）；
                        // 不是它的消息原样落到下面的既有解析器。
                        match orchestrator.handle_text(&protocol_conn, &text) {
                            UplinkOutcome::Handled => continue,
                            UplinkOutcome::Close => break,
                            UplinkOutcome::NotMine => {}
                        }
                        match serde_json::from_str::<ControlInboundMessage>(&text) {
                            Ok(ControlInboundMessage::HiddenSessions { sessions }) => {
                                config
                                    .ws_emitter()
                                    .set_hidden_sessions(&connection_id, &sessions);
                            }
                            Ok(ControlInboundMessage::IdentityAck { events }) => {
                                let keys: Vec<(String, String)> = events
                                    .into_iter()
                                    .map(|entry| (entry.session_id, entry.resume_id))
                                    .collect();
                                config.ws_emitter().ack_identity_events(&keys);
                            }
                            Ok(ControlInboundMessage::OutputAck { sessions }) => {
                                for entry in sessions {
                                    config.terminal_backend().ack_terminal_output(
                                        &entry.session_id,
                                        entry.processed_end_seq,
                                    );
                                }
                            }
                            Ok(ControlInboundMessage::SharedMcpUrls { servers }) => {
                                if is_desktop && !crate::shared_mcp_owner::active(&config) {
                                    let urls = servers
                                        .into_iter()
                                        .map(|entry| (entry.name, entry.url))
                                        .collect::<HashMap<_, _>>();
                                    config
                                        .terminal_backend()
                                        .set_shared_mcp_url_override(Some(urls));
                                }
                            }
                            // 未知消息静默忽略：新版 app 对旧 daemon 发新消息时
                            // 不应把连接搞崩。
                            Ok(ControlInboundMessage::Unknown) | Err(_) => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // 在途 uiCall 以 DESKTOP_DISCONNECTED 结束，primary 顺延（docs/123 §4.3）。
    orchestrator.connection_closed(&protocol_conn);

    // 连接结束：清掉它的 hidden 标记，否则重连后的新订阅会被旧标记压住，
    // 表现为「重连后永久收不到输出」且零报错。
    config.ws_emitter().clear_connection_hidden(&connection_id);

    if is_desktop {
        config.terminal_backend().set_shared_mcp_url_override(None);
        info!("shared MCP URL cache cleared; new sessions will not inject shared MCP");
    }

    if is_desktop {
        // guard 在函数返回时 drop，这里先打日志（-1 生效前的计数减一即最终值）
        info!(
            desktop_client_count = config.desktop_client_count().saturating_sub(1),
            "desktop control client disconnected"
        );
    }
}

async fn handle_ws(
    socket: WebSocket,
    session_id: String,
    config: DaemonConfig,
    caller: Option<String>,
) {
    config.touch_session(&session_id);
    let (mut tx, mut rx) = socket.split();
    let mut output = config
        .ws_emitter()
        .subscribe_with_connection(&session_id, caller.clone());
    let send = async {
        while let Some(message) = output.recv().await {
            if tx.send(Message::Text(message.into())).await.is_err() {
                break;
            }
        }
        let _ = tx.close().await;
    };
    let receive = async {
        while let Some(Ok(message)) = rx.next().await {
            let data = match message {
                Message::Text(text) => serde_json::from_str::<serde_json::Value>(&text)
                    .ok()
                    .and_then(|value| {
                        (value.get("type").and_then(|v| v.as_str()) == Some("input"))
                            .then(|| {
                                value
                                    .get("data")
                                    .and_then(|v| v.as_str())
                                    .map(str::to_owned)
                            })
                            .flatten()
                    }),
                Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).ok(),
                Message::Close(_) => break,
                _ => None,
            };
            let Some(data) = data else {
                continue;
            };
            if !config.may_write_session(&session_id, caller.as_deref()) {
                tracing::warn!(session_id, "rejected input from a non-owner connection");
                continue;
            }
            config.touch_session(&session_id);
            let backend = config.terminal_backend_arc();
            let id = session_id.clone();
            if let Err(error) = terminal_io(move || backend.write(&id, &data)).await {
                tracing::warn!(session_id, %error, "terminal socket input failed");
                break;
            }
        }
    };
    tokio::select! { _ = send => {}, _ = receive => {} }
    drop(output);
    config.ws_emitter().cleanup_session(&session_id);
}

pub(crate) fn authorize(
    headers: &HeaderMap,
    token: &str,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let expected = format!("Bearer {token}");
    let authorized = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == expected);

    if authorized {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "code": "UNAUTHORIZED",
                "message": "Invalid or missing Bearer token"
            })),
        ))
    }
}

fn json_error(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": message.into()
        })),
    )
}

fn json_error_with_params(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
    params: serde_json::Value,
) -> (StatusCode, Json<serde_json::Value>) {
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": message.into(),
            "params": params,
        })),
    )
}

fn internal_error(error: impl std::fmt::Display) -> (StatusCode, Json<serde_json::Value>) {
    json_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "INTERNAL_ERROR",
        error.to_string(),
    )
}

fn app_error(error: AppError) -> (StatusCode, Json<serde_json::Value>) {
    let status = match &error {
        AppError::NotFound(_) => StatusCode::NOT_FOUND,
        AppError::Message { .. } if error.code().is_some() => StatusCode::BAD_REQUEST,
        AppError::Message { .. } => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let body = serde_json::to_value(&error).unwrap_or_else(|_| {
        serde_json::json!({
            "code": "INTERNAL_ERROR",
            "message": "Failed to serialize daemon error"
        })
    });
    (status, Json(body))
}

fn not_found(message: impl Into<String>) -> (StatusCode, Json<serde_json::Value>) {
    json_error(StatusCode::NOT_FOUND, "NOT_FOUND", message.into())
}

fn not_found_from_error(error: impl std::fmt::Display) -> (StatusCode, Json<serde_json::Value>) {
    not_found(error.to_string())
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
