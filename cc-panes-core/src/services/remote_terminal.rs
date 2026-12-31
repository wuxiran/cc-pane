//! 远程设备上的终端会话（docs/111-multi-device.md 阶段 3）。
//!
//! 对端 cc-panes-web 的会话 API 与 cc-panes-daemon 同构（`/api/sessions*`、`/ws/{id}`，
//! WS 消息同为 output/exit/killed/desync），所以远程会话直接复用
//! `TerminalDaemonClient` + 桌面端现有的 daemon 事件桥，只是地址换成设备的
//! 端口转发、令牌换成设备令牌。
//!
//! - `DeviceTerminalBackend`：某台设备的会话后端；每次调用解析设备端点，SSH 隧道重建
//!   （本地端口变化）或令牌更新后自动换用新的 client。
//! - `RemoteSessionRouter`：会话 id → 设备的登记表，落盘（`remote-sessions.json`），
//!   应用重启后已打开的远程标签仍能重连。另记 launchId → 会话 id
//!   （`remote-session-launches.json`），让远程会话经访客令牌回连本机编排时能认出自己的标签。
//! - `RoutingTerminalBackend`：对调用方透明——登记过的会话走设备，其余走本地后端。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use crate::models::{
    CreateSessionRequest, StoreCheckpointOutcome, TerminalCheckpoint, TerminalRecoverySnapshot,
    TerminalReplaySnapshot, TerminalSessionProvenance,
};
use crate::models::{ResourcePolicyStatus, SessionResourcePolicy};
use crate::services::terminal_output_flow::OutputFlowDiagnostics;
use crate::services::terminal_service::{KillReason, SessionOutput, SessionStatus};
use crate::services::{
    AutomaticWriteAuthority, CreateSessionOutcome, DeviceDirectory, DeviceService,
    SessionPublisher, SessionStatusInfo, TerminalAdoptionSnapshot, TerminalBackend,
    TerminalDaemonClient, TerminalLinkContext,
};
use crate::utils::atomic_file::write_atomic;
use crate::utils::error::AppError;
use crate::utils::AppResult;

pub const REMOTE_SESSIONS_FILE: &str = "remote-sessions.json";
/// launchId → 会话 id（与 [`REMOTE_SESSIONS_FILE`] 同目录；单独成文件，旧文件格式不变）。
pub const REMOTE_SESSION_LAUNCHES_FILE: &str = "remote-session-launches.json";

/// 远程会话登记解除时的回调。桌面用它吊销编排访客令牌（core 不依赖编排）。
///
/// 只在会话真正结束（kill / 确认已不在）或设备被移除时触发；应用重启不触发。
pub trait RemoteSessionReleaseHook: Send + Sync {
    /// 某个带 launchId 的远程会话解除登记。
    fn launch_released(&self, launch_id: &str);
    /// 设备被移除。
    fn device_forgotten(&self, device_id: &str);
}

/// 某台设备上的会话后端。
pub struct DeviceTerminalBackend {
    device_id: String,
    directory: Arc<DeviceDirectory>,
    current: Mutex<Option<Arc<TerminalDaemonClient>>>,
    /// 最近一次拿到的会话状态。事件桥会定期按会话查状态，这里顺手记下，
    /// 让全局状态查询（`get_all_status`）不必为远程会话打网络。
    last_status: Mutex<HashMap<String, SessionStatusInfo>>,
}

impl DeviceTerminalBackend {
    pub fn new(device_id: impl Into<String>, directory: Arc<DeviceDirectory>) -> Self {
        Self {
            device_id: device_id.into(),
            directory,
            current: Mutex::new(None),
            last_status: Mutex::new(HashMap::new()),
        }
    }

    pub fn cached_status(&self, session_id: &str) -> Option<SessionStatusInfo> {
        self.last_status
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .get(session_id)
            .cloned()
    }

    fn remember_status(&self, session_id: &str, status: &Option<SessionStatusInfo>) {
        let mut cache = self
            .last_status
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        match status {
            Some(status) => {
                cache.insert(session_id.to_string(), status.clone());
            }
            None => {
                cache.remove(session_id);
            }
        }
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    fn inner(&self) -> AppResult<Arc<TerminalDaemonClient>> {
        let endpoint = self.directory.terminal_endpoint(&self.device_id)?;
        let addr = endpoint
            .base_url
            .strip_prefix("http://")
            .ok_or_else(|| {
                AppError::from(
                    "Remote terminals need an http:// device address (use the Tailscale IP or an SSH device)",
                )
            })?
            .trim_end_matches('/')
            .to_string();
        let token = endpoint
            .token
            .ok_or_else(|| AppError::from("This device has no access token yet"))?;
        let mut current = self.current.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(client) = current.as_ref() {
            if client.addr() == addr && client.token() == token {
                return Ok(client.clone());
            }
        }
        // The companion already claims new PTYs in its daemon. Wrapping this
        // in DaemonTerminalBackend would also start a client-side /claim loop
        // against Web (whose 404 is treated as success on legacy daemons).
        let client = Arc::new(TerminalDaemonClient::new(addr, token));
        *current = Some(client.clone());
        Ok(client)
    }

    /// 网络错误后调用：丢掉隧道和 client，下次重建。
    pub fn reset(&self) {
        self.directory.invalidate(&self.device_id);
        *self.current.lock().unwrap_or_else(|err| err.into_inner()) = None;
    }

    // A reset or timeout after a POST/DELETE is not evidence of non-delivery.
    // Refresh a broken tunnel for the next action, never replay this one.
    fn mutate<T>(&self, call: impl FnOnce(&TerminalDaemonClient) -> AppResult<T>) -> AppResult<T> {
        let result = call(self.inner()?.as_ref());
        if let Err(error) = &result {
            if error.code() == Some("DAEMON_REQUEST_OUTCOME_UNKNOWN") || is_transport_error(error) {
                self.reset();
            }
        }
        result
    }

    fn read<T>(&self, call: impl Fn(&TerminalDaemonClient) -> AppResult<T>) -> AppResult<T> {
        let backend = self.inner()?;
        match call(&backend) {
            Err(error) if is_transport_error(&error) => {
                // 隧道可能挂在已断开的 SSH 会话上：重建一次再试。
                self.reset();
                call(self.inner()?.as_ref())
            }
            other => other,
        }
    }
}

fn is_transport_error(error: &AppError) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    [
        "connection refused",
        "connection reset",
        "broken pipe",
        "timed out",
        "unexpected eof",
        "os error",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

impl TerminalBackend for DeviceTerminalBackend {
    fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        // 创建不重试：失败时无法确定对端是否已经起了进程。
        self.mutate(|backend| backend.create_session(request))
    }
    fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        self.mutate(|backend| backend.create_session_with_outcome(request))
    }
    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.mutate(|backend| backend.write_session(session_id, data))
    }
    fn write_reply(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.mutate(|backend| backend.write_session_with_source(session_id, data, Some("system")))
    }
    fn paste_text(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.mutate(|backend| backend.write_session_with_source(session_id, text, Some("paste")))
    }
    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.mutate(|backend| backend.submit_text_to_session(session_id, text))
    }
    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        self.mutate(|backend| backend.resize_session(session_id, cols, rows))
    }
    fn kill(&self, session_id: &str) -> AppResult<()> {
        self.mutate(|backend| backend.kill_session(session_id))
    }
    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        self.mutate(|backend| backend.kill_session_with_reason(session_id, reason))
    }
    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        self.read(TerminalDaemonClient::list_sessions)
    }
    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        let status = self.read(|backend| backend.get_session_status(session_id))?;
        self.remember_status(session_id, &status);
        Ok(status)
    }
    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        self.read(|backend| backend.get_session_output(session_id, lines))
    }
    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        self.read(|backend| backend.get_session_replay_snapshot(session_id))
    }
    fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        self.read(|backend| backend.web_recovery_snapshot(session_id))
    }
    fn event_stream_url(&self, session_id: &str) -> Option<String> {
        Some(self.inner().ok()?.websocket_url(session_id))
    }

    fn adopt_session(&self, session_id: &str) -> AppResult<bool> {
        // Only an explicit true confirms ownership. A failed request can be
        // retried by clicking the session again, never by forcing a claim.
        self.mutate(|backend| backend.adopt_web_session(session_id))
    }

    fn force_adopt_session(&self, _session_id: &str) -> AppResult<bool> {
        Err(AppError::coded(
            "FORCE_ADOPT_REMOTE_DENIED",
            "Remote sessions only support ordinary adoption. Retry after the previous lease expires.",
        ))
    }

    // release_session intentionally stays a no-op. Other device and browser
    // clients can be using the same Web process and its daemon lease.
}

/// 会话 id → 设备 id 登记表。
pub struct RemoteSessionRouter {
    path: PathBuf,
    launches_path: PathBuf,
    directory: Arc<DeviceDirectory>,
    sessions: RwLock<HashMap<String, String>>,
    /// launchId → 会话 id（本机发起、带 launchId 的远程会话）。
    launches: RwLock<HashMap<String, String>>,
    backends: Mutex<HashMap<String, Arc<DeviceTerminalBackend>>>,
    release_hook: OnceLock<Arc<dyn RemoteSessionReleaseHook>>,
}

fn read_map(path: &std::path::Path) -> HashMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<HashMap<String, String>>(&text).ok())
        .unwrap_or_default()
}

fn persist_map(path: &std::path::Path, map: &HashMap<String, String>) {
    let result = serde_json::to_string_pretty(map)
        .map_err(anyhow::Error::from)
        .and_then(|json| write_atomic(path, json));
    if let Err(error) = result {
        tracing::warn!(%error, path = %path.display(), "failed to persist remote session registry");
    }
}

impl RemoteSessionRouter {
    pub fn new(path: PathBuf, directory: Arc<DeviceDirectory>) -> Self {
        let sessions = read_map(&path);
        let launches_path = path.with_file_name(REMOTE_SESSION_LAUNCHES_FILE);
        let launches = read_map(&launches_path);
        Self {
            path,
            launches_path,
            directory,
            sessions: RwLock::new(sessions),
            launches: RwLock::new(launches),
            backends: Mutex::new(HashMap::new()),
            release_hook: OnceLock::new(),
        }
    }

    /// 装上解除登记回调（只能装一次，后装的忽略）。
    pub fn set_release_hook(&self, hook: Arc<dyn RemoteSessionReleaseHook>) {
        let _ = self.release_hook.set(hook);
    }

    /// 记下本机发起的远程会话的 launchId（会话须已 [`Self::register`]）。
    pub fn register_launch(&self, launch_id: &str, session_id: &str) {
        let mut launches = self.launches.write().unwrap_or_else(|err| err.into_inner());
        launches.insert(launch_id.to_string(), session_id.to_string());
        persist_map(&self.launches_path, &launches);
    }

    /// launchId 对应的、仍登记在本机的远程会话。
    pub fn session_for_launch(&self, launch_id: &str) -> Option<String> {
        let session_id = self
            .launches
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .get(launch_id)
            .cloned()?;
        self.device_of(&session_id).map(|_| session_id)
    }

    /// 去掉指向这些会话的 launchId，返回被去掉的 launchId。
    fn drop_launches_of(&self, session_ids: &[String]) -> Vec<String> {
        if session_ids.is_empty() {
            return Vec::new();
        }
        let mut launches = self.launches.write().unwrap_or_else(|err| err.into_inner());
        let dropped: Vec<String> = launches
            .iter()
            .filter(|(_, session)| session_ids.contains(session))
            .map(|(launch, _)| launch.clone())
            .collect();
        if !dropped.is_empty() {
            for launch in &dropped {
                launches.remove(launch);
            }
            persist_map(&self.launches_path, &launches);
        }
        dropped
    }

    pub fn devices(&self) -> &Arc<DeviceService> {
        self.directory.devices()
    }

    pub fn directory(&self) -> &Arc<DeviceDirectory> {
        &self.directory
    }

    /// 已登记远程会话的最近已知状态（不打网络）。
    pub fn cached_statuses(&self) -> Vec<SessionStatusInfo> {
        let sessions = self
            .sessions
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        let backends = self.backends.lock().unwrap_or_else(|err| err.into_inner());
        sessions
            .iter()
            .filter_map(|(session_id, device_id)| {
                backends.get(device_id)?.cached_status(session_id)
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .is_empty()
    }

    pub fn device_backend(&self, device_id: &str) -> Arc<DeviceTerminalBackend> {
        self.backends
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .entry(device_id.to_string())
            .or_insert_with(|| {
                Arc::new(DeviceTerminalBackend::new(
                    device_id,
                    self.directory.clone(),
                ))
            })
            .clone()
    }

    pub fn device_of(&self, session_id: &str) -> Option<String> {
        self.sessions
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .get(session_id)
            .cloned()
    }

    pub fn backend_for_session(&self, session_id: &str) -> Option<Arc<DeviceTerminalBackend>> {
        let device_id = self.device_of(session_id)?;
        // 设备已被移除：登记作废，交回本地后端（会得到"会话不存在"）。
        self.devices().get(&device_id)?;
        Some(self.device_backend(&device_id))
    }

    /// Opening another device's existing PTY must not publish a writable
    /// local tab until that device confirms an ordinary Web lease.
    pub fn attach_session(&self, session_id: &str, device_id: &str) -> AppResult<()> {
        let backend = self.device_backend(device_id);
        if backend
            .get_session_status(session_id)?
            .is_none_or(|status| status.status.is_terminal())
        {
            return Err(AppError::from(format!(
                "Session {session_id} no longer exists on this device"
            )));
        }
        if !backend.adopt_session(session_id)? {
            return Err(AppError::coded(
                "SESSION_CLAIMED",
                "Another instance holds this session. Retry after its lease expires.",
            ));
        }
        self.register(session_id, device_id);
        Ok(())
    }

    pub fn register(&self, session_id: &str, device_id: &str) {
        let mut sessions = self.sessions.write().unwrap_or_else(|err| err.into_inner());
        sessions.insert(session_id.to_string(), device_id.to_string());
        self.persist(&sessions);
    }

    /// 会话结束：解除登记，去掉它的 launchId 并逐个通知回调（吊销访客令牌）。
    pub fn unregister(&self, session_id: &str) {
        {
            let mut sessions = self.sessions.write().unwrap_or_else(|err| err.into_inner());
            if sessions.remove(session_id).is_some() {
                self.persist(&sessions);
            }
        }
        let released = self.drop_launches_of(&[session_id.to_string()]);
        if let Some(hook) = self.release_hook.get() {
            for launch_id in &released {
                hook.launch_released(launch_id);
            }
        }
    }

    /// 移除设备时一并清掉它的会话登记与 launchId，并通知回调。
    pub fn forget_device(&self, device_id: &str) {
        let removed: Vec<String> = {
            let mut sessions = self.sessions.write().unwrap_or_else(|err| err.into_inner());
            let removed: Vec<String> = sessions
                .iter()
                .filter(|(_, owner)| owner.as_str() == device_id)
                .map(|(session, _)| session.clone())
                .collect();
            if !removed.is_empty() {
                sessions.retain(|_, owner| owner != device_id);
                self.persist(&sessions);
            }
            removed
        };
        self.drop_launches_of(&removed);
        self.backends
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(device_id);
        if let Some(hook) = self.release_hook.get() {
            hook.device_forgotten(device_id);
        }
    }

    fn persist(&self, sessions: &HashMap<String, String>) {
        persist_map(&self.path, sessions);
    }
}

/// 透明路由：登记为远程的会话走对应设备，其余全部走本地后端。
///
/// 全局性的调用（列出全部状态、认领快照、launch 相关）只看本地：远程会话的状态由
/// 事件桥按会话轮询 / 推流，不能让每次全局查询都打一遍网络。
pub struct RoutingTerminalBackend {
    local: Arc<dyn TerminalBackend>,
    router: Arc<RemoteSessionRouter>,
}

impl RoutingTerminalBackend {
    pub fn new(local: Arc<dyn TerminalBackend>, router: Arc<RemoteSessionRouter>) -> Self {
        Self { local, router }
    }

    fn route(&self, session_id: &str) -> Arc<dyn TerminalBackend> {
        match self.router.backend_for_session(session_id) {
            Some(remote) => remote,
            None => self.local.clone(),
        }
    }
}

impl TerminalBackend for RoutingTerminalBackend {
    fn create_session(&self, request: CreateSessionRequest) -> AppResult<String> {
        self.local.create_session(request)
    }
    fn create_session_with_outcome(
        &self,
        request: CreateSessionRequest,
    ) -> AppResult<CreateSessionOutcome> {
        self.local.create_session_with_outcome(request)
    }
    fn create_session_published(
        &self,
        request: CreateSessionRequest,
        publisher: &SessionPublisher,
    ) -> AppResult<CreateSessionOutcome> {
        self.local.create_session_published(request, publisher)
    }
    fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.route(session_id).write(session_id, data)
    }
    fn write_reply(&self, session_id: &str, data: &str) -> AppResult<()> {
        self.route(session_id).write_reply(session_id, data)
    }
    fn paste_text(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.route(session_id).paste_text(session_id, text)
    }
    fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        self.route(session_id)
            .submit_text_to_session(session_id, text)
    }
    fn is_paste_ready(&self, session_id: &str) -> AppResult<bool> {
        self.route(session_id).is_paste_ready(session_id)
    }
    fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
        self.route(session_id).resize(session_id, cols, rows)
    }
    fn kill(&self, session_id: &str) -> AppResult<()> {
        let result = self.route(session_id).kill(session_id);
        if result.is_ok() {
            self.router.unregister(session_id);
        }
        result
    }
    fn release_owned_sessions(&self) -> AppResult<()> {
        self.local.release_owned_sessions()
    }
    fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
        let result = self.route(session_id).kill_with_reason(session_id, reason);
        if result.is_ok() {
            self.router.unregister(session_id);
        }
        result
    }
    fn kill_and_confirm(
        &self,
        session_id: &str,
        reason: KillReason,
        within: std::time::Duration,
    ) -> AppResult<crate::services::terminal_backend::KillConfirmation> {
        let result = self
            .route(session_id)
            .kill_and_confirm(session_id, reason, within);
        if result.is_ok() {
            self.router.unregister(session_id);
        }
        result
    }
    fn cancel_launch(&self, launch_id: &str) -> AppResult<()> {
        self.local.cancel_launch(launch_id)
    }
    fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
        let mut statuses = self.local.get_all_status()?;
        statuses.extend(self.router.cached_statuses());
        Ok(statuses)
    }
    fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
        self.route(session_id).get_session_status(session_id)
    }
    fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
        self.route(session_id).get_session_output(session_id, lines)
    }
    fn get_session_replay_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalReplaySnapshot>> {
        self.route(session_id)
            .get_session_replay_snapshot(session_id)
    }
    fn store_session_checkpoint(
        &self,
        session_id: &str,
        checkpoint: TerminalCheckpoint,
    ) -> AppResult<StoreCheckpointOutcome> {
        self.route(session_id)
            .store_session_checkpoint(session_id, checkpoint)
    }
    fn get_session_recovery_snapshot(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalRecoverySnapshot>> {
        self.route(session_id)
            .get_session_recovery_snapshot(session_id)
    }
    fn ack_terminal_output(&self, session_id: &str, processed_end_seq: u64) {
        self.route(session_id)
            .ack_terminal_output(session_id, processed_end_seq)
    }
    fn get_terminal_flow_diagnostics(&self, session_id: &str) -> Option<OutputFlowDiagnostics> {
        self.route(session_id)
            .get_terminal_flow_diagnostics(session_id)
    }
    fn get_session_launch_env(
        &self,
        session_id: &str,
    ) -> Option<crate::services::terminal_service::SessionLaunchEnv> {
        self.route(session_id).get_session_launch_env(session_id)
    }

    fn get_redaction_stats(
        &self,
        session_id: &str,
    ) -> Option<crate::services::redact_gateway::RedactionStats> {
        self.route(session_id).get_redaction_stats(session_id)
    }
    fn get_redaction_status(
        &self,
        session_id: &str,
    ) -> crate::services::redact_gateway::RedactionRouteStatus {
        self.route(session_id).get_redaction_status(session_id)
    }
    fn set_shared_mcp_url_override(&self, urls: Option<HashMap<String, String>>) {
        self.local.set_shared_mcp_url_override(urls)
    }
    fn apply_scrollback_setting(&self, scrollback_rows: u32) {
        self.local.apply_scrollback_setting(scrollback_rows)
    }
    fn find_session_id_by_launch_id(&self, launch_id: &str) -> AppResult<Option<String>> {
        // 本地优先；没有时看本机发起的远程会话（访客令牌调用方据此认出自己的标签）。
        match self.local.find_session_id_by_launch_id(launch_id) {
            Ok(Some(found)) => Ok(Some(found)),
            Ok(None) => Ok(self.router.session_for_launch(launch_id)),
            Err(error) => match self.router.session_for_launch(launch_id) {
                Some(found) => Ok(Some(found)),
                None => Err(error),
            },
        }
    }
    fn apply_hook_status(&self, session_id: &str, status: SessionStatus) -> AppResult<()> {
        self.route(session_id).apply_hook_status(session_id, status)
    }
    fn set_resource_policy(
        &self,
        session_id: &str,
        policy: SessionResourcePolicy,
    ) -> AppResult<ResourcePolicyStatus> {
        self.route(session_id)
            .set_resource_policy(session_id, policy)
    }
    fn clear_job_memory_warning(&self, session_id: &str) -> AppResult<bool> {
        self.route(session_id).clear_job_memory_warning(session_id)
    }
    fn event_stream_url(&self, session_id: &str) -> Option<String> {
        self.route(session_id).event_stream_url(session_id)
    }
    fn adopt_session(&self, session_id: &str) -> AppResult<bool> {
        self.route(session_id).adopt_session(session_id)
    }
    fn force_adopt_session(&self, session_id: &str) -> AppResult<bool> {
        self.route(session_id).force_adopt_session(session_id)
    }
    fn release_session(&self, session_id: &str) -> AppResult<()> {
        self.route(session_id).release_session(session_id)
    }
    fn session_claims(&self) -> AppResult<HashMap<String, String>> {
        self.local.session_claims()
    }
    fn claims_supported(&self) -> bool {
        self.local.claims_supported()
    }
    fn automatic_write_authority(&self, session_id: &str) -> AppResult<AutomaticWriteAuthority> {
        self.route(session_id).automatic_write_authority(session_id)
    }
    fn adoption_snapshot(&self) -> AppResult<TerminalAdoptionSnapshot> {
        self.local.adoption_snapshot()
    }
    fn session_provenance(&self, session_id: &str) -> AppResult<Option<TerminalSessionProvenance>> {
        self.route(session_id).session_provenance(session_id)
    }
    fn terminal_link_context(&self, session_id: &str) -> AppResult<Option<TerminalLinkContext>> {
        self.route(session_id).terminal_link_context(session_id)
    }
}

#[cfg(test)]
#[path = "remote_terminal_tests.rs"]
mod tests;
