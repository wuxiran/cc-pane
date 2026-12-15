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
mod tests {

    /// 未知 CLI id 经 flatten 进来的实时启动请求也必须报错，不能回落到 Claude
    /// （旧 daemon 收到新 UI 的新 CLI 时的场景）；老客户端只发 launchClaude 仍然可用。
    #[test]
    fn create_session_request_rejects_unknown_cli_tool() {
        let error = serde_json::from_value::<super::CreateSessionRequest>(serde_json::json!({
            "projectPath": "/tmp/project",
            "launchClaude": true,
            "cliTool": "some-future-cli",
        }))
        .err()
        .expect("unknown cliTool must be rejected")
        .to_string();
        assert!(
            error.contains("unknown CLI tool 'some-future-cli'"),
            "{error}"
        );

        let legacy = serde_json::from_value::<super::CreateSessionRequest>(serde_json::json!({
            "projectPath": "/tmp/project",
            "launchClaude": true,
        }))
        .expect("legacy launchClaude request");
        assert_eq!(legacy.core.cli_tool, super::CliTool::None);
        assert!(legacy.core.launch_claude);
    }

    /// 跨侧契约：app 侧 control link 发的 hiddenSessions JSON 必须能被这里
    /// 解析（两边各自演进时这条测试是唯一的形状锁）。
    #[test]
    fn control_inbound_hidden_sessions_parses() {
        let msg: ControlInboundMessage =
            serde_json::from_str(r#"{"type":"hiddenSessions","sessions":["s1","s2"]}"#)
                .expect("parse");
        match msg {
            ControlInboundMessage::HiddenSessions { sessions } => {
                assert_eq!(sessions, vec!["s1".to_string(), "s2".to_string()]);
            }
            other => panic!("expected HiddenSessions, got {other:?}"),
        }
    }

    #[test]
    fn control_inbound_shared_mcp_urls_parses() {
        let msg: ControlInboundMessage = serde_json::from_str(
            r#"{"type":"sharedMcpUrls","servers":[{"name":"wechat","url":"http://127.0.0.1:3100/mcp"}]}"#,
        )
        .expect("parse");
        match msg {
            ControlInboundMessage::SharedMcpUrls { servers } => {
                assert_eq!(servers.len(), 1);
                assert_eq!(servers[0].name, "wechat");
                assert_eq!(servers[0].url, "http://127.0.0.1:3100/mcp");
            }
            other => panic!("expected SharedMcpUrls, got {other:?}"),
        }
    }

    /// docs/123 §7：旧 daemon 忽略新 hello。`ControlInboundMessage` 就是旧 daemon 的
    /// 入站解析器（本步没有给它加变体），协议 v1 的每条上行到它这里都只能是 Unknown。
    #[test]
    fn legacy_inbound_parser_ignores_every_protocol_v1_uplink() {
        for golden in cc_panes_api::control::fixtures::UPLINKS {
            let msg: ControlInboundMessage = serde_json::from_str(golden.json)
                .unwrap_or_else(|e| panic!("{}: {e}", golden.file));
            assert!(
                matches!(msg, ControlInboundMessage::Unknown),
                "{} must be ignored by a pre-S7 daemon",
                golden.file
            );
        }
    }

    #[test]
    fn control_inbound_unknown_is_tolerated() {
        let msg: ControlInboundMessage =
            serde_json::from_str(r#"{"type":"futureThing","x":1}"#).expect("parse");
        assert!(matches!(msg, ControlInboundMessage::Unknown));
    }
    use std::sync::{Arc, Mutex};

    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use cc_panes_core::models::TerminalBufferMode;
    use cc_panes_core::services::terminal_service::SessionStatus;
    use cc_panes_core::services::CreateSessionOutcome;
    use cc_panes_core::utils::AppResult;
    use tower::ServiceExt;

    use super::*;

    #[test]
    fn app_error_preserves_provider_code_and_safe_params() {
        let error = AppError::coded_with_params(
            "PROVIDER_NOT_FOUND",
            "Provider was not found",
            HashMap::from([
                ("cliTool".to_string(), "claude".to_string()),
                ("providerId".to_string(), "deleted-provider".to_string()),
            ]),
        );

        let (status, Json(body)) = app_error(error);

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"], "PROVIDER_NOT_FOUND");
        assert_eq!(body["params"]["providerId"], "deleted-provider");
        assert!(!body.to_string().contains("apiKey"));
    }

    #[test]
    fn create_session_response_serializes_an_explicit_null_resolved_model() {
        let value = serde_json::to_value(CreateSessionResponse {
            session_id: "session-native".to_string(),
            reused_existing: false,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
        })
        .expect("serialize create response");

        assert!(value.get("resolvedModelId").is_some());
        assert!(value["resolvedModelId"].is_null());
    }

    #[derive(Default)]
    pub(super) struct MockTerminalBackend {
        created: Mutex<Vec<CoreCreateSessionRequest>>,
        status_unavailable: AtomicBool,
        preparation_gate:
            Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
        resolved_model_id: Mutex<Option<String>>,
        resolved_account_id: Mutex<Option<String>>,
        resolved_provider_id: Mutex<Option<String>>,
        writes: Mutex<Vec<(String, String)>>,
        submits: Mutex<Vec<(String, String)>>,
        resizes: Mutex<Vec<(String, u16, u16)>>,
        kills: Mutex<Vec<String>>,
        kill_reasons: Mutex<Vec<(String, KillReason)>>,
        hook_statuses: Mutex<Vec<(String, SessionStatus)>>,
        checkpoints: Mutex<Vec<(String, TerminalCheckpoint)>>,
        recovery_snapshot_calls: Mutex<Vec<String>>,
        resource_policies: Mutex<Vec<(String, SessionResourcePolicy)>>,
    }

    impl TerminalBackend for MockTerminalBackend {
        fn create_session(&self, request: CoreCreateSessionRequest) -> AppResult<String> {
            self.created.lock().unwrap().push(request);
            Ok("session-1".to_string())
        }

        fn create_session_with_outcome(
            &self,
            request: CoreCreateSessionRequest,
        ) -> AppResult<CreateSessionOutcome> {
            let session_id = self.create_session(request)?;
            Ok(CreateSessionOutcome {
                session_id,
                reused_existing: false,
                resolved_model_id: self.resolved_model_id.lock().unwrap().clone(),
                resolved_account_id: self.resolved_account_id.lock().unwrap().clone(),
                resolved_provider_id: self.resolved_provider_id.lock().unwrap().clone(),
            })
        }

        fn create_session_published(
            &self,
            request: CoreCreateSessionRequest,
            publisher: &cc_panes_core::services::SessionPublisher,
        ) -> AppResult<cc_panes_core::services::CreateSessionOutcome> {
            if let Some((started, release)) = self.preparation_gate.lock().unwrap().take() {
                started.send(()).unwrap();
                release.recv().unwrap();
            }
            let mut outcome = None;
            publisher("session-1", &mut || {
                outcome = Some(
                    self.create_session_with_outcome(request.clone())
                        .map_err(anyhow::Error::new)?,
                );
                Ok(())
            })
            .map_err(AppError::from)?;
            Ok(outcome.expect("published mock session"))
        }

        fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
            self.writes
                .lock()
                .unwrap()
                .push((session_id.to_string(), data.to_string()));
            Ok(())
        }

        fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
            self.submits
                .lock()
                .unwrap()
                .push((session_id.to_string(), text.to_string()));
            Ok(())
        }

        fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
            self.resizes
                .lock()
                .unwrap()
                .push((session_id.to_string(), cols, rows));
            Ok(())
        }

        fn kill(&self, session_id: &str) -> AppResult<()> {
            self.kills.lock().unwrap().push(session_id.to_string());
            Ok(())
        }

        fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
            self.kill_reasons
                .lock()
                .unwrap()
                .push((session_id.to_string(), reason));
            self.kill(session_id)
        }

        fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
            if self.status_unavailable.load(Ordering::Relaxed) {
                return Err(AppError::from("mock status unavailable".to_string()));
            }
            if self.created.lock().unwrap().is_empty() {
                return Ok(Vec::new());
            }

            Ok(vec![SessionStatusInfo {
                session_id: "session-1".to_string(),
                status: SessionStatus::Idle,
                last_output_at: 100,
                pid: Some(42),
                exit_code: None,
                current_tool_name: None,
                current_tool_use_id: None,
                current_tool_summary: None,
                updated_at: 120,
                osc_progress: None,
                resource_policy: None,
                job_memory_warning: None,
                runtime_kind: None,
                wsl_distro: None,
                heavy_queue: None,
            }])
        }

        fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
            Ok(self
                .get_all_status()?
                .into_iter()
                .find(|status| status.session_id == session_id))
        }

        fn get_terminal_flow_diagnostics(
            &self,
            session_id: &str,
        ) -> Option<cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics> {
            (session_id == "session-1").then(|| {
                cc_panes_core::services::terminal_output_flow::OutputFlowGate::new()
                    .diagnostics(session_id)
            })
        }

        fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
            Ok(SessionOutput {
                exited: None,
                retained: None,
                session_id: session_id.to_string(),
                lines: vec!["ready".to_string()],
            })
        }

        fn get_session_replay_snapshot(
            &self,
            _session_id: &str,
        ) -> AppResult<Option<TerminalReplaySnapshot>> {
            Ok(Some(TerminalReplaySnapshot {
                data: "\u{1b}[2J".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
            }))
        }

        fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
            // 约定：launch id "launch-1" 映射到 "session-1"，其余无。
            Ok((launch_id == "launch-1").then(|| "session-1".to_string()))
        }

        fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
            self.hook_statuses
                .lock()
                .unwrap()
                .push((session_id.to_string(), status));
            Ok(())
        }

        fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
            Ok(session_id == "session-1")
        }

        fn set_resource_policy(
            &self,
            session_id: &str,
            policy: SessionResourcePolicy,
        ) -> AppResult<ResourcePolicyStatus> {
            if session_id == "missing" {
                return Err(AppError::NotFound("Session not found".to_string()));
            }
            self.resource_policies
                .lock()
                .unwrap()
                .push((session_id.to_string(), policy));
            Ok(ResourcePolicyStatus::from_outcome(
                &cc_panes_core::models::PolicyOutcome::Applied,
                &policy,
            ))
        }

        fn store_session_checkpoint(
            &self,
            session_id: &str,
            checkpoint: TerminalCheckpoint,
        ) -> AppResult<StoreCheckpointOutcome> {
            // 约定：只有 "session-1" 存在；anchor 0 模拟 stale 拒收。
            if session_id != "session-1" {
                return Err(AppError::NotFound(format!(
                    "Session not found: {session_id}"
                )));
            }
            if checkpoint.anchor_seq == 0 {
                return Ok(StoreCheckpointOutcome::RejectedStaleAnchor);
            }
            let anchor_seq = checkpoint.anchor_seq;
            self.checkpoints
                .lock()
                .unwrap()
                .push((session_id.to_string(), checkpoint));
            Ok(StoreCheckpointOutcome::Accepted { anchor_seq })
        }

        /// 约定同 store：只有 "session-1" 存在，其余返回 None（→ handler 404）。
        fn get_session_recovery_snapshot(
            &self,
            session_id: &str,
        ) -> AppResult<Option<cc_panes_core::models::TerminalRecoverySnapshot>> {
            self.recovery_snapshot_calls
                .lock()
                .unwrap()
                .push(session_id.to_string());
            if session_id != "session-1" {
                return Ok(None);
            }
            Ok(Some(cc_panes_core::models::TerminalRecoverySnapshot {
                checkpoint: Some(TerminalCheckpoint {
                    checkpoint_epoch: 7,
                    anchor_seq: 5,
                    snapshot_ansi: "PHOTO".to_string(),
                    buffer_mode: TerminalBufferMode::Normal,
                    cols: 80,
                    rows: 24,
                    checkpointed_at_ms: 1,
                }),
                delta: "TAIL".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                end_seq: 9,
                checkpoint_epoch: 7,
                delta_geometry: None,
                delta_resizes: Vec::new(),
            }))
        }
    }

    pub(super) fn test_config(
        token: &str,
        addr: &str,
        backend: Arc<MockTerminalBackend>,
    ) -> DaemonConfig {
        DaemonConfig::new(
            token.to_string(),
            addr.parse().expect("socket addr"),
            backend,
            Arc::new(SshCredentialService::new_memory()),
            Arc::new(WsEmitter::new()),
            "/default/project".to_string(),
        )
    }

    #[test]
    fn settings_reload_due_rate_limits_to_min_interval() {
        let now = Instant::now();
        assert!(settings_reload_due(None, now), "first reload is always due");
        assert!(
            !settings_reload_due(Some(now), now + Duration::from_millis(1999)),
            "second reload inside the window must be skipped"
        );
        assert!(settings_reload_due(
            Some(now),
            now + SETTINGS_RELOAD_MIN_INTERVAL
        ));
    }

    #[test]
    fn reload_settings_if_due_rereads_changed_files_immediately_and_otherwise_once_per_window() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("test-token", "127.0.0.1:12345", backend);
        // 未注册设置服务：静默不动。
        assert!(!config.reload_settings_if_due());

        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        // `writer` 扮演 app：同一份 config.toml 的另一个进程内写者。
        let writer = SettingsService::new_with_config_path(config_path.clone());
        let mut app_settings = writer.get_settings();
        app_settings.terminal.daemon_orphan_ttl_minutes = 30;
        writer.update_settings(app_settings.clone()).unwrap();
        let settings = Arc::new(SettingsService::new_with_config_path(config_path));
        assert_eq!(
            settings.get_settings().terminal.daemon_orphan_ttl_minutes,
            30
        );
        config.set_settings_service(settings.clone());

        // app 改了文件：首次重读立即生效。
        app_settings.terminal.daemon_orphan_ttl_minutes = 50;
        writer.update_settings(app_settings.clone()).unwrap();
        assert!(config.reload_settings_if_due());
        assert_eq!(
            settings.get_settings().terminal.daemon_orphan_ttl_minutes,
            50
        );

        // 2 s 窗口内文件没变：不重读。
        assert!(!config.reload_settings_if_due());

        // 2 s 窗口内文件变了：立刻重读（隐私开关刚打开就建会话不能用旧值，docs/117）。
        app_settings.terminal.daemon_orphan_ttl_minutes = 70;
        writer.update_settings(app_settings).unwrap();
        assert!(config.reload_settings_if_due());
        assert_eq!(
            settings.get_settings().terminal.daemon_orphan_ttl_minutes,
            70
        );
        assert!(!config.reload_settings_if_due());
    }

    #[tokio::test]
    async fn slow_creation_does_not_block_existing_session_operations() {
        let backend = Arc::new(MockTerminalBackend::default());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *backend.preparation_gate.lock().unwrap() = Some((started_tx, release_rx));
        let config = test_config("test-token", "127.0.0.1:12345", backend.clone());
        let request = Request::builder()
            .method("POST")
            .uri("/api/sessions")
            .header(header::AUTHORIZATION, "Bearer test-token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({"projectPath":"/test", "cols":80, "rows":24}).to_string(),
            ))
            .unwrap();
        let create = tokio::spawn(router(config.clone()).oneshot(request));
        tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
            .await
            .unwrap()
            .unwrap();
        let request = Request::builder()
            .uri("/api/sessions")
            .header(header::AUTHORIZATION, "Bearer test-token")
            .body(Body::empty())
            .unwrap();
        let concurrent =
            tokio::time::timeout(Duration::from_secs(1), router(config).oneshot(request)).await;
        // Always release the blocking mock before checking assertions.
        release_tx.send(()).unwrap();
        let created = create.await.unwrap().unwrap();
        assert_eq!(
            concurrent
                .expect("other sessions must stay responsive")
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(created.status(), StatusCode::CREATED);
        assert_eq!(backend.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn temporary_provider_secrets_route_requires_auth_and_updates_daemon_memory() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = DaemonConfig::new(
            "secret".to_string(),
            "127.0.0.1:12345".parse().expect("socket addr"),
            backend,
            Arc::new(SshCredentialService::new_memory()),
            Arc::new(WsEmitter::new()),
            "/default/project".to_string(),
        );
        // daemon 自己没有可用的钥匙串：只能用主程序推过来的值。
        let store = Arc::new(ProviderSecretStore::unavailable());
        config.set_provider_secret_store(store.clone());
        let body = serde_json::json!({
            "entries": { "p1/account/default/key": "sk-pushed" },
        })
        .to_string();
        let request = |authorized: bool| {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/api/provider-secrets/temporary")
                .header(header::CONTENT_TYPE, "application/json");
            if authorized {
                builder = builder.header(header::AUTHORIZATION, "Bearer secret");
            }
            builder.body(Body::from(body.clone())).expect("request")
        };

        let unauthorized = router(config.clone())
            .oneshot(request(false))
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert!(store.load("p1/account/default/key").is_err());

        let accepted = router(config)
            .oneshot(request(true))
            .await
            .expect("response");
        assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            store
                .load("p1/account/default/key")
                .expect("load pushed secret")
                .as_deref(),
            Some("sk-pushed")
        );
    }

    #[tokio::test]
    async fn temporary_ssh_password_route_requires_auth_and_updates_daemon_memory() {
        let backend = Arc::new(MockTerminalBackend::default());
        let credentials = Arc::new(SshCredentialService::new_memory());
        let config = DaemonConfig::new(
            "secret".to_string(),
            "127.0.0.1:12345".parse().expect("socket addr"),
            backend,
            credentials.clone(),
            Arc::new(WsEmitter::new()),
            "/default/project".to_string(),
        );
        let body = serde_json::json!({
            "machineId": "machine-1",
            "password": "temporary-secret",
        })
        .to_string();

        let unauthorized = router(config.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/ssh-credentials/temporary")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.clone()))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let accepted = router(config)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/ssh-credentials/temporary")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::from(body))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(accepted.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            credentials
                .load_connection_password("machine-1")
                .expect("load password")
                .as_deref(),
            Some("temporary-secret")
        );
    }

    fn mark_session_live(backend: &MockTerminalBackend) {
        let request = serde_json::from_value(serde_json::json!({
            "projectPath": "/repo",
            "cols": 80,
            "rows": 24
        }))
        .expect("core create request");
        backend
            .create_session(request)
            .expect("mock session creation");
    }

    fn expected_session_create_request(
        expected_session_id: &str,
        instance_id: &str,
        project_path: &str,
    ) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/api/sessions")
            .header(header::AUTHORIZATION, "Bearer secret")
            .header(INSTANCE_HEADER, instance_id)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                serde_json::json!({
                    "projectPath": project_path,
                    "cols": 80,
                    "rows": 24,
                    "cliTool": "codex",
                    "resumeId": "resume-1",
                    "expectedSavedSessionId": expected_session_id,
                    "originLayoutId": "layout-current",
                    "originTabId": "tab-current",
                    "originTerminalPaneId": "leaf-current"
                })
                .to_string(),
            ))
            .expect("request")
    }

    fn install_test_provenance(config: &DaemonConfig, project_path: &str) {
        config.inner.session_provenance.write().insert(
            "session-1".to_string(),
            TerminalSessionProvenance {
                session_id: "session-1".to_string(),
                daemon_generation: config.inner.started_at,
                birth_nonce: "birth-1".to_string(),
                origin_instance_id: Some("inst-old".to_string()),
                origin_layout_id: Some("layout-origin".to_string()),
                origin_tab_id: Some("tab-origin".to_string()),
                origin_terminal_pane_id: Some("leaf-origin".to_string()),
                project_path: project_path.to_string(),
                runtime_kind: "local".to_string(),
                cli_tool: "codex".to_string(),
                resume_id: Some("resume-1".to_string()),
                created_at_ms: 1,
            },
        );
    }

    fn checkpoint_upload_request(session_id: &str, anchor_seq: u64, token: bool) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("/api/sessions/{session_id}/checkpoint"))
            .header(header::CONTENT_TYPE, "application/json");
        if token {
            builder = builder.header(header::AUTHORIZATION, "Bearer secret");
        }
        builder
            .body(Body::from(
                serde_json::json!({
                    "checkpointEpoch": 7,
                    "anchorSeq": anchor_seq,
                    "snapshotAnsi": "PHOTO",
                    "bufferMode": "normal",
                    "cols": 80,
                    "rows": 24,
                    "checkpointedAtMs": 1,
                })
                .to_string(),
            ))
            .expect("request")
    }

    #[tokio::test]
    async fn checkpoint_upload_accepts_and_returns_anchor_seq() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18094", backend.clone());

        let response = router(config)
            .oneshot(checkpoint_upload_request("session-1", 5, true))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body"),
        )
        .expect("json");
        assert_eq!(body["accepted"], true);
        assert_eq!(body["anchorSeq"], 5);
        let stored = backend.checkpoints.lock().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].0, "session-1");
        assert_eq!(stored[0].1.snapshot_ansi, "PHOTO");
    }

    #[tokio::test]
    async fn checkpoint_upload_rejection_maps_to_409_with_structured_code() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18095", backend);

        let response = router(config)
            .oneshot(checkpoint_upload_request("session-1", 0, true))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body: serde_json::Value = serde_json::from_slice(
            &to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body"),
        )
        .expect("json");
        assert_eq!(body["code"], "STALE_ANCHOR");
    }

    #[tokio::test]
    async fn checkpoint_upload_requires_token_and_existing_session() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18096", backend);

        let unauthorized = router(config.clone())
            .oneshot(checkpoint_upload_request("session-1", 5, false))
            .await
            .expect("unauthorized response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let missing = router(config)
            .oneshot(checkpoint_upload_request("session-nope", 5, true))
            .await
            .expect("missing response");
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    }

    // ===== recovery-snapshot 读链（M3b-3）=====

    fn recovery_snapshot_request(session_id: &str, token: bool) -> Request<Body> {
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/api/sessions/{session_id}/recovery-snapshot"));
        if token {
            builder = builder.header(header::AUTHORIZATION, "Bearer secret");
        }
        builder.body(Body::empty()).expect("request")
    }

    async fn json_body(response: axum::response::Response) -> serde_json::Value {
        serde_json::from_slice(
            &to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body"),
        )
        .expect("json")
    }

    #[tokio::test]
    async fn recovery_snapshot_requires_token() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18097", backend.clone());

        let response = router(config)
            .oneshot(recovery_snapshot_request("session-1", false))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(
            backend.recovery_snapshot_calls.lock().unwrap().is_empty(),
            "鉴权失败必须在碰后端之前短路"
        );
    }

    #[tokio::test]
    async fn recovery_snapshot_returns_checkpoint_and_delta_shape() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18098", backend.clone());

        let response = router(config.clone())
            .oneshot(recovery_snapshot_request("session-1", true))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        assert_eq!(body["checkpoint"]["snapshotAnsi"], "PHOTO");
        assert_eq!(body["checkpoint"]["anchorSeq"], 5);
        assert_eq!(body["delta"], "TAIL");
        assert_eq!(body["bufferMode"], "normal");
        assert_eq!(body["endSeq"], 9);
        assert_eq!(body["checkpointEpoch"], 7);
        assert_eq!(
            backend.recovery_snapshot_calls.lock().unwrap().as_slice(),
            ["session-1"]
        );
        // 读快照算活动：不 touch 的话恢复中的会话会被 idle reaper 当死会话收掉。
        assert!(
            config.session_activity_snapshot().contains_key("session-1"),
            "读 recovery-snapshot 必须刷新会话活跃时间"
        );
    }

    /// 404 必须带结构化 `code=NOT_FOUND`。这是 app 侧区分「会话真没了」与
    /// 「旧 daemon 缺这条路由」的**唯一**信号：裸 404 会被判成
    /// CHECKPOINT_UNSUPPORTED，把一次正常的会话消失升级成永久能力关断。
    #[tokio::test]
    async fn recovery_snapshot_missing_session_is_404_with_structured_code() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18099", backend);

        let response = router(config)
            .oneshot(recovery_snapshot_request("session-nope", true))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = json_body(response).await;
        assert_eq!(
            body["code"], "NOT_FOUND",
            "裸 404 会被 app 侧误判成旧 daemon 缺路由"
        );
    }

    #[tokio::test]
    async fn create_with_live_expected_session_claims_and_reuses_it_atomically() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let config = test_config("secret", "127.0.0.1:18085", backend.clone());
        install_test_provenance(&config, "/repo");

        let response = router(config.clone())
            .oneshot(expected_session_create_request(
                "session-1",
                "inst-new",
                "/repo",
            ))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::CREATED);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let response: CreateSessionResponse =
            serde_json::from_slice(&bytes).expect("create response");
        assert_eq!(response.session_id, "session-1");
        assert_eq!(
            backend.created.lock().unwrap().len(),
            1,
            "must not spawn a resume PTY"
        );
        assert_eq!(
            config.session_claim_owner("session-1").as_deref(),
            Some("inst-new")
        );
    }

    #[tokio::test]
    async fn missing_expected_session_creates_only_one_replacement_across_requests() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18089", backend.clone());

        let first = router(config.clone())
            .oneshot(expected_session_create_request(
                "missing-session",
                "inst-new",
                "/repo",
            ))
            .await
            .expect("first response");
        assert_eq!(first.status(), StatusCode::CREATED);
        let first: CreateSessionResponse = serde_json::from_slice(
            &to_bytes(first.into_body(), usize::MAX)
                .await
                .expect("first body"),
        )
        .expect("first create response");
        assert_eq!(first.session_id, "session-1");
        assert!(!first.reused_existing);

        let second = router(config.clone())
            .oneshot(expected_session_create_request(
                "missing-session",
                "inst-new",
                "/repo",
            ))
            .await
            .expect("second response");
        assert_eq!(second.status(), StatusCode::CREATED);
        let second: CreateSessionResponse = serde_json::from_slice(
            &to_bytes(second.into_body(), usize::MAX)
                .await
                .expect("second body"),
        )
        .expect("second create response");
        assert_eq!(second.session_id, "session-1");
        assert!(second.reused_existing);
        assert_eq!(backend.created.lock().unwrap().len(), 1);

        let conflict = router(config)
            .oneshot(expected_session_create_request(
                "missing-session",
                "inst-other",
                "/repo",
            ))
            .await
            .expect("conflict response");
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(backend.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn create_with_live_expected_session_fails_closed_on_claim_conflict() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let config = test_config("secret", "127.0.0.1:18086", backend.clone());
        install_test_provenance(&config, "/repo");
        config
            .try_claim_session("session-1", "inst-other", None)
            .expect("initial claim");

        let response = router(config)
            .oneshot(expected_session_create_request(
                "session-1",
                "inst-new",
                "/repo",
            ))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            backend.created.lock().unwrap().len(),
            1,
            "must not spawn after conflict"
        );
    }

    #[tokio::test]
    async fn create_with_live_expected_session_fails_closed_without_provenance() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let config = test_config("secret", "127.0.0.1:18087", backend.clone());

        let response = router(config)
            .oneshot(expected_session_create_request(
                "session-1",
                "inst-new",
                "/repo",
            ))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            backend.created.lock().unwrap().len(),
            1,
            "must not spawn without evidence"
        );
    }

    #[tokio::test]
    async fn create_with_live_expected_session_fails_closed_on_identity_mismatch() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let config = test_config("secret", "127.0.0.1:18088", backend.clone());
        install_test_provenance(&config, "/different-repo");

        let response = router(config)
            .oneshot(expected_session_create_request(
                "session-1",
                "inst-new",
                "/repo",
            ))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            backend.created.lock().unwrap().len(),
            1,
            "must not spawn on mismatch"
        );
    }

    // ===== 会话写权限租约（docs/61 阶段 2）=====

    fn write_request(session: &str, instance: Option<&str>) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(format!("/api/sessions/{session}/write"))
            .header(header::AUTHORIZATION, "Bearer secret")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(instance) = instance {
            builder = builder.header(INSTANCE_HEADER, instance);
        }
        builder
            .body(Body::from(r#"{"data":"hi"}"#))
            .expect("request")
    }

    fn claim_request(session: &str, body: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/api/sessions/{session}/claim"))
            .header(header::AUTHORIZATION, "Bearer secret")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request")
    }

    /// 向后兼容的核心不变式：没有任何实例 claim 过的会话，写入照旧放行。
    /// 否则运行中的旧版客户端会在 daemon 升级瞬间全部失去输入能力。
    #[tokio::test]
    async fn unclaimed_session_accepts_anonymous_writes() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18090", backend.clone()));

        let response = app
            .oneshot(write_request("s1", None))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        assert_eq!(backend.writes.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn claimed_session_rejects_writes_from_other_instances() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let config = test_config("secret", "127.0.0.1:18091", backend.clone());
        let app = router(config);

        let granted = app
            .clone()
            .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
            .await
            .expect("response");
        assert_eq!(granted.status(), StatusCode::OK);

        // 持有者可以写
        let owner_write = app
            .clone()
            .oneshot(write_request("session-1", Some("inst-a")))
            .await
            .expect("response");
        assert_eq!(owner_write.status(), StatusCode::NO_CONTENT);

        // 别的实例被挡
        let other_write = app
            .clone()
            .oneshot(write_request("session-1", Some("inst-b")))
            .await
            .expect("response");
        assert_eq!(other_write.status(), StatusCode::CONFLICT);

        // 匿名调用方在有租约时同样被挡
        let anonymous_write = app
            .oneshot(write_request("session-1", None))
            .await
            .expect("response");
        assert_eq!(anonymous_write.status(), StatusCode::CONFLICT);

        assert_eq!(
            backend.writes.lock().unwrap().len(),
            1,
            "只应有持有者的那一次写入"
        );
    }

    #[tokio::test]
    async fn second_instance_cannot_steal_a_live_claim() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let app = router(test_config("secret", "127.0.0.1:18092", backend));

        let first = app
            .clone()
            .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
            .await
            .expect("response");
        assert_eq!(first.status(), StatusCode::OK);

        let second = app
            .clone()
            .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-b"}"#))
            .await
            .expect("response");
        assert_eq!(second.status(), StatusCode::CONFLICT);

        // 同一持有者重复 claim = 续租，幂等
        let renew = app
            .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
            .await
            .expect("response");
        assert_eq!(renew.status(), StatusCode::OK);
    }

    async fn claim_body(response: axum::response::Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        serde_json::from_slice(&bytes).expect("json body")
    }

    /// 用户显式「抢回写权限」：force 无视现持有者转移租约，前任随即失去写权限。
    #[tokio::test]
    async fn force_claim_takes_over_a_live_claim() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let config = test_config("secret", "127.0.0.1:18097", backend.clone());
        let app = router(config.clone());

        let first = app
            .clone()
            .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
            .await
            .expect("response");
        assert_eq!(first.status(), StatusCode::OK);
        let first_body = claim_body(first).await;
        assert!(
            first_body.get("forced").is_none() && first_body.get("previousOwner").is_none(),
            "普通 claim 的响应形状不变：{first_body}"
        );

        let forced = app
            .clone()
            .oneshot(claim_request(
                "session-1",
                r#"{"appInstanceId":"inst-b","force":true}"#,
            ))
            .await
            .expect("response");
        assert_eq!(forced.status(), StatusCode::OK);
        let body = claim_body(forced).await;
        assert_eq!(body["granted"], true);
        assert_eq!(body["forced"], true);
        assert_eq!(body["owner"], "inst-b");
        assert_eq!(body["previousOwner"], "inst-a");
        assert_eq!(
            config.session_claim_owner("session-1").as_deref(),
            Some("inst-b")
        );

        // 前任写入立即被挡；新持有者可写
        let old_owner_write = app
            .clone()
            .oneshot(write_request("session-1", Some("inst-a")))
            .await
            .expect("response");
        assert_eq!(old_owner_write.status(), StatusCode::CONFLICT);
        let new_owner_write = app
            .clone()
            .oneshot(write_request("session-1", Some("inst-b")))
            .await
            .expect("response");
        assert_eq!(new_owner_write.status(), StatusCode::NO_CONTENT);

        // 前任的续租（普通 claim）拿到 409 → 客户端走既有 report_claim_lost 降只读，且不会反抢
        let old_owner_renew = app
            .oneshot(claim_request("session-1", r#"{"appInstanceId":"inst-a"}"#))
            .await
            .expect("response");
        assert_eq!(old_owner_renew.status(), StatusCode::CONFLICT);
        assert_eq!(backend.writes.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn force_claim_on_unclaimed_session_reports_no_previous_owner() {
        let backend = Arc::new(MockTerminalBackend::default());
        mark_session_live(&backend);
        let app = router(test_config("secret", "127.0.0.1:18098", backend));

        let response = app
            .oneshot(claim_request(
                "session-1",
                r#"{"appInstanceId":"inst-a","force":true}"#,
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = claim_body(response).await;
        assert_eq!(body["forced"], true);
        assert!(body.get("previousOwner").is_none(), "{body}");
    }

    /// force 不放宽「只能 claim 真实存在的会话」。
    #[tokio::test]
    async fn force_claim_still_rejects_missing_sessions() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18099", backend));

        let response = app
            .oneshot(claim_request(
                "missing-session",
                r#"{"appInstanceId":"inst-a","force":true}"#,
            ))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn force_claim_ignores_expired_or_self_previous_owner() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18100", backend);

        config
            .try_claim_session("s1", "inst-a", None)
            .expect("claim");
        assert_eq!(config.force_claim_session("s1", "inst-a", None), None);

        config.inner.session_claims.write().insert(
            "s1".to_string(),
            SessionClaim {
                owner: "inst-b".to_string(),
                expires_at: Instant::now() - Duration::from_secs(1),
            },
        );
        assert_eq!(config.force_claim_session("s1", "inst-a", None), None);
        assert_eq!(config.session_claim_owner("s1").as_deref(), Some("inst-a"));
    }

    #[test]
    fn hidden_gate_is_per_connection_even_when_lease_owner_is_shared() {
        use cc_panes_core::constants::events as EV;
        use cc_panes_core::events::EventEmitter;

        // 桌面与随附 web 服务共用同一个租约身份，但各自的 WS 连接身份不同：
        // 桌面切后台上报 hidden 只能掐自己的订阅，web（手机/平板）照常收流。
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18101", backend);
        config
            .try_claim_session("s1", "lease-shared", None)
            .expect("claim");

        let emitter = config.ws_emitter();
        let mut desktop = emitter.subscribe_with_connection("s1", Some("app-desktop".into()));
        let mut web = emitter.subscribe_with_connection("s1", Some("app-web".into()));
        emitter.set_hidden_sessions("app-desktop", &["s1".to_string()]);
        emitter
            .emit(
                EV::TERMINAL_OUTPUT,
                serde_json::json!({ "sessionId": "s1", "data": "hello" }),
            )
            .expect("web subscriber still receives output");

        assert!(
            desktop.try_recv().is_err(),
            "desktop subscription is hidden"
        );
        assert!(
            web.try_recv().is_ok(),
            "web subscription must keep streaming"
        );
        assert!(config.may_write_session("s1", Some("lease-shared")));
    }

    #[tokio::test]
    async fn nonexistent_session_cannot_be_claimed() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18093", backend));

        let response = app
            .oneshot(claim_request(
                "missing-session",
                r#"{"appInstanceId":"inst-a"}"#,
            ))
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn expired_claim_frees_the_session() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18093", backend);

        // TTL 会被 clamp 到下限 5s，所以直接构造一条已过期的租约验证判定逻辑
        config
            .try_claim_session("s1", "inst-a", Some(CLAIM_TTL_MIN_MS))
            .expect("claim granted");
        assert_eq!(config.session_claim_owner("s1").as_deref(), Some("inst-a"));
        assert!(!config.may_write_session("s1", Some("inst-b")));

        config.inner.session_claims.write().insert(
            "s1".to_string(),
            SessionClaim {
                owner: "inst-a".to_string(),
                expires_at: Instant::now() - Duration::from_secs(1),
            },
        );

        assert_eq!(config.session_claim_owner("s1"), None, "过期租约不算持有");
        assert!(
            config.may_write_session("s1", Some("inst-b")),
            "过期后任何实例都能接手"
        );
        assert!(config.live_session_claims().is_empty());
    }

    #[test]
    fn claim_ttl_is_clamped() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18094", backend);

        let too_short = config
            .try_claim_session("s1", "inst-a", Some(1))
            .expect("claim");
        let too_long = config
            .try_claim_session("s2", "inst-a", Some(u64::MAX))
            .expect("claim");

        let now = Instant::now();
        assert!(too_short.expires_at >= now + Duration::from_millis(CLAIM_TTL_MIN_MS / 2));
        assert!(too_long.expires_at <= now + Duration::from_millis(CLAIM_TTL_MAX_MS));
    }

    #[test]
    fn session_teardown_drops_the_claim() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18095", backend);

        config
            .try_claim_session("s1", "inst-a", None)
            .expect("claim");
        config.remove_session_activity("s1");

        assert_eq!(config.session_claim_owner("s1"), None);
        assert!(config.live_session_claims().is_empty());
    }

    #[test]
    fn only_the_owner_can_release() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18096", backend);

        config
            .try_claim_session("s1", "inst-a", None)
            .expect("claim");

        assert!(!config.release_session_claim("s1", "inst-b"));
        assert_eq!(config.session_claim_owner("s1").as_deref(), Some("inst-a"));
        assert!(config.release_session_claim("s1", "inst-a"));
        assert_eq!(config.session_claim_owner("s1"), None);
    }

    #[test]
    fn generate_token_returns_64_hex_chars() {
        let token = generate_token();
        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|char| char.is_ascii_hexdigit()));
    }

    #[test]
    fn manifest_contains_connection_details() {
        let temp_dir =
            std::env::temp_dir().join(format!("cc-panes-daemon-test-{}", current_epoch_millis()));
        let config = test_config(
            "test-token",
            "127.0.0.1:18081",
            Arc::new(MockTerminalBackend::default()),
        );

        let path = write_manifest(&temp_dir, &config).expect("write manifest");
        let data = std::fs::read_to_string(&path).expect("read manifest");
        let manifest: DaemonManifest = serde_json::from_str(&data).expect("parse manifest");

        assert_eq!(manifest.addr, "127.0.0.1:18081");
        assert_eq!(manifest.token, "test-token");
        let _ = std::fs::remove_dir_all(temp_dir);
    }

    #[tokio::test]
    async fn health_reports_identity_matching_manifest_generation() {
        let config = test_config(
            "secret",
            "127.0.0.1:18082",
            Arc::new(MockTerminalBackend::default()),
        );
        let expected_started_at = config.inner.started_at;
        let response = router(config)
            .oneshot(
                Request::builder()
                    .uri("/api/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        let health: HealthResponse = serde_json::from_slice(&bytes).expect("health");
        assert_eq!(health.service, "cc-panes-daemon");
        assert_eq!(health.pid, std::process::id());
        assert_eq!(health.started_at, expected_started_at);
    }

    /// 脱敏网关（docs/117）：预检路由立刻重读设置并如实回答开关状态；统计路由对不经网关的
    /// 会话返回 null。两条都要鉴权。
    #[tokio::test]
    async fn redact_gateway_routes_require_auth_and_report_the_fresh_setting() {
        let config = test_config(
            "secret",
            "127.0.0.1:18082",
            Arc::new(MockTerminalBackend::default()),
        );
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let writer = SettingsService::new_with_config_path(config_path.clone());
        let settings = Arc::new(SettingsService::new_with_config_path(config_path));
        config.set_settings_service(settings.clone());
        // 先触发一次限频重读：之后 2 s 内普通路径不会再读文件。
        assert!(config.reload_settings_if_due());
        let mut on = writer.get_settings();
        on.privacy.redact_gateway = true;
        writer.update_settings(on).unwrap();

        let app = router(config);
        let prepare = |auth: bool| {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/api/redact-gateway/prepare");
            if auth {
                builder = builder.header(header::AUTHORIZATION, "Bearer secret");
            }
            builder.body(Body::from("{}")).unwrap()
        };
        let unauthorized = app.clone().oneshot(prepare(false)).await.unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let response = app.clone().oneshot(prepare(true)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(body["supported"], true);
        assert_eq!(
            body["enabled"], true,
            "prepare must bypass the 2 s reload window"
        );

        let stats = app
            .oneshot(
                Request::builder()
                    .uri("/api/sessions/session-1/redactions")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stats.status(), StatusCode::OK);
        let body = to_bytes(stats.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], b"null");
    }

    #[tokio::test]
    async fn flow_diagnostics_require_auth_and_return_the_daemon_snapshot() {
        let app = router(test_config(
            "secret",
            "127.0.0.1:18082",
            Arc::new(MockTerminalBackend::default()),
        ));
        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sessions/session-1/output-flow")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        for (id, exists) in [("session-1", true), ("unknown", false)] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/sessions/{id}/output-flow"))
                        .header(header::AUTHORIZATION, "Bearer secret")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let value: Option<
                cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics,
            > = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value.is_some(), exists);
            if let Some(value) = value {
                assert_eq!(value.session_id, id);
            }
        }
    }

    #[tokio::test]
    async fn status_requires_bearer_token() {
        let config = test_config(
            "secret",
            "127.0.0.1:18082",
            Arc::new(MockTerminalBackend::default()),
        );
        let app = router(config);

        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/daemon/status")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let authorized = app
            .oneshot(
                Request::builder()
                    .uri("/api/daemon/status")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(authorized.status(), StatusCode::OK);

        let bytes = to_bytes(authorized.into_body(), usize::MAX)
            .await
            .expect("body");
        let status: DaemonStatus = serde_json::from_slice(&bytes).expect("daemon status");
        assert_eq!(status.status, "ok");
        assert_eq!(status.addr, "127.0.0.1:18082");
        assert_eq!(status.session_count, 0);
    }

    #[tokio::test]
    async fn kill_route_forwards_reason_query_and_defaults_to_unknown() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18090", backend.clone());
        let app = router(config);

        let with_reason = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/sessions/session-1?reason=orphan-reclaim")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(with_reason.status(), StatusCode::NO_CONTENT);

        let without_reason = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/sessions/session-2")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(without_reason.status(), StatusCode::NO_CONTENT);

        let reasons = backend.kill_reasons.lock().unwrap().clone();
        assert_eq!(
            reasons,
            vec![
                ("session-1".to_string(), KillReason::OrphanReclaim),
                ("session-2".to_string(), KillReason::Unknown),
            ]
        );
    }

    #[tokio::test]
    async fn status_reports_desktop_control_client_count() {
        let config = test_config(
            "secret",
            "127.0.0.1:18091",
            Arc::new(MockTerminalBackend::default()),
        );

        assert_eq!(config.status().desktop_client_count, 0);

        let guard_a = config.register_desktop_client(Some("a".into())).unwrap();
        let guard_b = config.register_desktop_client(None).unwrap();
        assert_eq!(config.status().desktop_client_count, 2);

        drop(guard_a);
        assert_eq!(config.status().desktop_client_count, 1);
        drop(guard_b);
        assert_eq!(config.status().desktop_client_count, 0);
    }

    async fn idle_request(config: &DaemonConfig, caller: &str) -> bool {
        let response = router(config.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/daemon/shutdown-if-idle")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(INSTANCE_HEADER, caller)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice::<ShutdownResponse>(&bytes)
            .unwrap()
            .accepted
    }

    #[tokio::test]
    async fn idle_shutdown_rechecks_desktop_identity_and_closes_admission() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18083", backend.clone());
        let signal = config.shutdown_signal();
        let response = router(config.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/daemon/shutdown-if-idle")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let a = config.register_desktop_client(Some("a".into())).unwrap();
        assert_eq!(config.status().desktop_client_count, 1);
        let b = config.register_desktop_client(Some("b".into())).unwrap();
        assert!(!idle_request(&config, "a").await);
        drop(a);
        // Same count as at preflight, but now a different desktop owns the socket.
        assert!(!idle_request(&config, "a").await);
        drop(b);
        let legacy = config.register_desktop_client(None).unwrap();
        assert!(!idle_request(&config, "a").await);
        drop(legacy);
        let _own = config.register_desktop_client(Some("a".into())).unwrap();
        assert!(!*signal.borrow());
        assert!(idle_request(&config, "a").await);
        assert!(*signal.borrow());
        assert!(config.register_desktop_client(Some("b".into())).is_none());
        assert!(!idle_request(&config, "a").await);
        let response = router(config)
            .oneshot(expected_session_create_request("old", "a", "/repo"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(backend.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn idle_shutdown_waits_for_detached_creation_and_protects_published_session() {
        let backend = Arc::new(MockTerminalBackend::default());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *backend.preparation_gate.lock().unwrap() = Some((started_tx, release_rx));
        let config = test_config("secret", "127.0.0.1:18083", backend.clone());
        let signal = config.shutdown_signal();
        assert_eq!(config.status().session_count, 0);
        let create = tokio::spawn(
            router(config.clone()).oneshot(expected_session_create_request("old", "web", "/repo")),
        );
        tokio::task::spawn_blocking(move || started_rx.recv_timeout(Duration::from_secs(5)))
            .await
            .unwrap()
            .unwrap();
        create.abort();
        let _ = create.await;
        // The HTTP handler is gone, while its blocking task has not registered a PTY yet.
        let accepted = idle_request(&config, "desktop").await;
        release_tx.send(()).unwrap();
        assert!(!accepted);
        tokio::time::timeout(Duration::from_secs(5), async {
            while config.inner.admission.lock().creating != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(config.status().session_count, 1);
        assert!(!idle_request(&config, "desktop").await);
        assert!(!*signal.borrow());
    }

    #[tokio::test]
    async fn idle_shutdown_refuses_unreadable_registry_and_releases_failed_create_slots() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18083", backend.clone());
        backend.status_unavailable.store(true, Ordering::Relaxed);
        assert!(!idle_request(&config, "a").await);
        backend.status_unavailable.store(false, Ordering::Relaxed);
        let first = config.begin_create().unwrap();
        let second = config.begin_create().unwrap();
        drop(first);
        assert!(!idle_request(&config, "a").await);
        drop(second);
        assert!(idle_request(&config, "a").await);
    }

    #[tokio::test]
    async fn idle_shutdown_refuses_while_daemon_hosted_work_is_busy() {
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:18083", backend);
        let busy = Arc::new(AtomicBool::new(true));
        let probe = busy.clone();
        config.add_busy_probe(Arc::new(move || probe.load(Ordering::SeqCst)));
        let signal = config.shutdown_signal();
        assert!(!idle_request(&config, "a").await);
        assert!(!*signal.borrow());
        busy.store(false, Ordering::SeqCst);
        assert!(idle_request(&config, "a").await);
        assert!(*signal.borrow());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn idle_shutdown_and_hosted_work_admission_are_one_decision() {
        use cc_panes_core::services::hosted_work::HOST_STOPPING;
        use std::sync::{mpsc, Barrier};
        let backend = Arc::new(MockTerminalBackend::default());
        let config = test_config("secret", "127.0.0.1:0", backend);

        // Work admitted first (e.g. a mesh message acked, its worker not yet
        // running): every probe says idle, the shutdown is still refused.
        let ticket = config.hosted_work().admit().unwrap();
        assert!(!config.shutdown_if_idle(None));
        assert!(!*config.shutdown_signal().borrow());
        drop(ticket);

        // Shutdown deciding first: an admission arriving mid-decision waits for
        // it and is refused with a retryable error instead of being acked.
        let deciding = Arc::new(Barrier::new(2));
        let (go, wait) = mpsc::channel::<()>();
        let wait = parking_lot::Mutex::new(wait);
        {
            let deciding = deciding.clone();
            config.add_busy_probe(Arc::new(move || {
                deciding.wait();
                wait.lock().recv().unwrap();
                false
            }));
        }
        let stopper = {
            let config = config.clone();
            std::thread::Builder::new()
                .spawn(move || config.shutdown_if_idle(None))
                .unwrap()
        };
        deciding.wait();
        let admitter = {
            let work = config.hosted_work();
            std::thread::Builder::new()
                .spawn(move || work.admit().map(drop))
                .unwrap()
        };
        std::thread::sleep(Duration::from_millis(100));
        go.send(()).unwrap();
        assert!(stopper.join().unwrap());
        assert!(*config.shutdown_signal().borrow());
        let refused = admitter.join().unwrap().unwrap_err();
        assert_eq!(refused.code(), Some(HOST_STOPPING));
    }

    #[tokio::test]
    async fn shutdown_requires_token_and_signals_graceful_shutdown() {
        let config = test_config(
            "secret",
            "127.0.0.1:18083",
            Arc::new(MockTerminalBackend::default()),
        );
        let mut shutdown_rx = config.shutdown_signal();
        // Explicit stop remains unconditional even while an upgrade would be refused.
        let _desktop = config
            .register_desktop_client(Some("other".into()))
            .unwrap();
        let _creation = config.begin_create().unwrap();
        let app = router(config);

        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/daemon/shutdown")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert!(!*shutdown_rx.borrow_and_update());

        let authorized = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/daemon/shutdown")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(authorized.status(), StatusCode::OK);
        shutdown_rx.changed().await.expect("shutdown signal");
        assert!(*shutdown_rx.borrow_and_update());
    }

    #[tokio::test]
    async fn find_by_launch_and_hook_status_routes_delegate_to_backend() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18091", backend.clone()));

        // by-launch 命中 → 200 + sessionId。
        let hit = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sessions-by-launch/launch-1")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(hit.status(), StatusCode::OK);
        let bytes = to_bytes(hit.into_body(), usize::MAX).await.expect("body");
        let parsed: FindByLaunchResponse = serde_json::from_slice(&bytes).expect("find response");
        assert_eq!(parsed.session_id, "session-1");

        // by-launch 未命中 → 404。
        let miss = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sessions-by-launch/nope")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(miss.status(), StatusCode::NOT_FOUND);

        // hook-status → 204 且被 backend 记录。
        let applied = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions/session-1/hook-status")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"status":"toolRunning"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(applied.status(), StatusCode::NO_CONTENT);
        let recorded = backend.hook_statuses.lock().unwrap();
        assert_eq!(
            recorded.as_slice(),
            &[("session-1".to_string(), SessionStatus::ToolRunning)]
        );
    }

    #[tokio::test]
    async fn job_memory_warning_clear_route_requires_token_and_reports_cleared_flag() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18093", backend.clone()));

        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions/session-1/job-memory-warning/clear")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        for (session, expected) in [("session-1", true), ("other", false)] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/sessions/{session}/job-memory-warning/clear"))
                        .header(header::AUTHORIZATION, "Bearer secret")
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
            assert_eq!(parsed["cleared"], expected, "{session}");
        }
    }

    #[tokio::test]
    async fn resource_policy_route_requires_token_maps_missing_session_and_echoes_status() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18092", backend.clone()));
        let body = r#"{"lowerPriority":true,"cpuWeight":null,"ecoQos":true}"#;

        // 401：无 token
        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions/session-1/resource-policy")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert!(backend.resource_policies.lock().unwrap().is_empty());

        // 404：会话不存在 → 结构化 NOT_FOUND（客户端据此区分"daemon 太旧"）
        let missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions/missing/resource-policy")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let bytes = to_bytes(missing.into_body(), usize::MAX)
            .await
            .expect("body");
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(parsed["code"], "NOT_FOUND");

        // 200：策略到达 backend，状态体原样回传
        let applied = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions/session-1/resource-policy")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(applied.status(), StatusCode::OK);
        let bytes = to_bytes(applied.into_body(), usize::MAX)
            .await
            .expect("body");
        let status: ResourcePolicyStatus = serde_json::from_slice(&bytes).expect("status");
        assert_eq!(
            status.outcome,
            cc_panes_core::models::PolicyOutcomeKind::Applied
        );
        assert!(status.eco_qos && status.lower_priority);
        let recorded = backend.resource_policies.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, "session-1");
        assert!(recorded[0].1.eco_qos);
    }

    #[tokio::test]
    async fn terminal_routes_require_token_and_delegate_to_backend() {
        let backend = Arc::new(MockTerminalBackend::default());
        *backend.resolved_model_id.lock().unwrap() = Some("provider-default".to_string());
        *backend.resolved_account_id.lock().unwrap() = Some("work".to_string());
        *backend.resolved_provider_id.lock().unwrap() = Some("provider-a".to_string());
        let app = router(test_config("secret", "127.0.0.1:18084", backend.clone()));

        let unauthorized = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"projectPath":"/repo"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let created = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"projectPath":"/repo","cols":100,"rows":40,"prompt":"inspect","extraEnv":{"RUNNER_ENV":"1"}}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(created.status(), StatusCode::CREATED);
        let bytes = to_bytes(created.into_body(), usize::MAX)
            .await
            .expect("body");
        let response: CreateSessionResponse =
            serde_json::from_slice(&bytes).expect("create response");
        assert_eq!(response.session_id, "session-1");
        assert_eq!(
            response.resolved_model_id.as_deref(),
            Some("provider-default")
        );
        assert_eq!(response.resolved_account_id.as_deref(), Some("work"));
        assert_eq!(response.resolved_provider_id.as_deref(), Some("provider-a"));
        assert_eq!(
            backend.created.lock().unwrap()[0]
                .extra_env
                .as_ref()
                .and_then(|env| env.get("RUNNER_ENV"))
                .map(String::as_str),
            Some("1")
        );

        let status = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sessions/session-1/status")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(status.status(), StatusCode::OK);

        let write = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions/session-1/write")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"data":"abc"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(write.status(), StatusCode::NO_CONTENT);

        let created_requests = backend.created.lock().unwrap();
        assert_eq!(created_requests[0].project_path, "/repo");
        assert_eq!(created_requests[0].cols, 100);
        assert_eq!(created_requests[0].rows, 40);
        assert_eq!(
            created_requests[0].initial_prompt.as_deref(),
            Some("inspect")
        );
        drop(created_requests);
        assert_eq!(
            backend.writes.lock().unwrap().as_slice(),
            &[("session-1".to_string(), "abc".to_string())]
        );
    }

    #[tokio::test]
    async fn daemon_accepts_remote_launch_options() {
        let backend = Arc::new(MockTerminalBackend::default());
        let app = router(test_config("secret", "127.0.0.1:18085", backend.clone()));

        let ssh_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"projectPath":"/repo","ssh":{"host":"example.com","remotePath":"/srv/repo"}}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(ssh_response.status(), StatusCode::CREATED);

        let wsl_response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"projectPath":"/repo","wsl":{"remotePath":"/mnt/c/repo","distro":"Ubuntu"}}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(wsl_response.status(), StatusCode::CREATED);

        let created = backend.created.lock().unwrap();
        assert_eq!(created.len(), 2);
        assert_eq!(
            created[0].ssh.as_ref().map(|ssh| ssh.host.as_str()),
            Some("example.com")
        );
        assert_eq!(
            created[0].ssh.as_ref().map(|ssh| ssh.remote_path.as_str()),
            Some("/srv/repo")
        );
        if let Some(wsl) = created[1].wsl.as_ref() {
            assert_eq!(wsl.remote_path.as_str(), "/mnt/c/repo");
            assert_eq!(wsl.distro.as_deref(), Some("Ubuntu"));
        } else {
            assert_eq!(created[1].project_path.as_str(), "/mnt/c/repo");
        }
    }

    #[tokio::test]
    async fn daemon_rejects_combined_ssh_and_wsl_launch_options() {
        let app = router(test_config(
            "secret",
            "127.0.0.1:18086",
            Arc::new(MockTerminalBackend::default()),
        ));

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sessions")
                    .header(header::AUTHORIZATION, "Bearer secret")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"projectPath":"/repo","ssh":{"host":"example.com","remotePath":"/repo"},"wsl":{"remotePath":"/repo"}}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[cfg(test)]
#[path = "orchestrator_control_ws_tests.rs"]
mod orchestrator_control_ws_tests;

#[cfg(test)]
#[path = "orchestrator_host_ws_tests.rs"]
mod orchestrator_host_ws_tests;

#[cfg(test)]
#[path = "shared_mcp_owner_tests.rs"]
mod shared_mcp_owner_tests;
