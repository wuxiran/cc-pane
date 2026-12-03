use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use crate::models::{AuthMethod, CliTool, CreateSessionRequest};
use crate::services::{
    DaemonTerminalBackend, InProcessTerminalBackend, LaunchProfileService, ProviderService,
    SettingsService, SshMachineService, TerminalBackend, TerminalDaemonClient,
    TerminalDaemonControlLink, TerminalDaemonLifecycle, TerminalService, WorkspaceService,
};
use crate::utils::{AppError, AppPaths, AppResult};
use cc_panes_core::services::claude_trust_service::{self, TrustWriteOutcome};
use cc_panes_core::services::remote_terminal::{RemoteSessionRouter, RoutingTerminalBackend};
use tauri::Manager;
use tracing::{info, warn};

#[derive(Clone)]
pub struct TerminalBackendState {
    inner: Arc<RwLock<TerminalBackendStateInner>>,
    /// Serializes the slow retire/start sequence without holding `inner` across I/O.
    daemon_upgrade_lock: Arc<Mutex<()>>,
    /// 其他设备上的会话登记（docs/111）。setup 后注入；为空时 `backend()` 零开销直通本地。
    remote: Arc<std::sync::OnceLock<Arc<RemoteSessionRouter>>>,
}

struct TerminalBackendStateInner {
    backend: Arc<dyn TerminalBackend>,
    kind: TerminalBackendKind,
    /// daemon 模式下保留 client 供控制链路 / 客户端计数查询使用
    daemon_client: Option<TerminalDaemonClient>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalBackendKind {
    InProcess,
    Daemon,
}

pub struct CreatedTerminalSession {
    pub session_id: String,
    pub backend: Arc<dyn TerminalBackend>,
    pub reused_existing: bool,
    pub resolved_model_id: Option<String>,
    pub resolved_account_id: Option<String>,
    /// 实际用的供应商，和 `resolved_account_id` 成对；原生启动为 None。
    pub resolved_provider_id: Option<String>,
}

struct RecoveredTerminalDaemon {
    client: TerminalDaemonClient,
    backend: Arc<dyn TerminalBackend>,
}

impl RecoveredTerminalDaemon {
    fn from_client(client: TerminalDaemonClient) -> Self {
        let backend = Arc::new(DaemonTerminalBackend::new(client.clone()));
        Self { client, backend }
    }
}

impl TerminalBackendState {
    pub fn new(backend: Arc<dyn TerminalBackend>) -> Self {
        Self {
            inner: Arc::new(RwLock::new(TerminalBackendStateInner {
                backend,
                kind: TerminalBackendKind::InProcess,
                daemon_client: None,
            })),
            daemon_upgrade_lock: Arc::new(Mutex::new(())),
            remote: Arc::default(),
        }
    }

    pub fn set_remote_router(&self, router: Arc<RemoteSessionRouter>) {
        let _ = self.remote.set(router);
    }

    pub fn remote_router(&self) -> Option<Arc<RemoteSessionRouter>> {
        self.remote.get().cloned()
    }

    /// 该会话是否在其他设备上（输出要经事件桥从对端拉取）。
    pub fn is_remote_session(&self, session_id: &str) -> bool {
        self.remote
            .get()
            .is_some_and(|router| router.device_of(session_id).is_some())
    }

    pub fn from_env_or_in_process(
        terminal_service: Arc<TerminalService>,
        app_paths: &AppPaths,
    ) -> Self {
        if let Some(client) = daemon_client_from_env(app_paths) {
            return Self {
                inner: Arc::new(RwLock::new(TerminalBackendStateInner {
                    backend: Arc::new(DaemonTerminalBackend::new(client.clone())),
                    kind: TerminalBackendKind::Daemon,
                    daemon_client: Some(client),
                })),
                daemon_upgrade_lock: Arc::new(Mutex::new(())),
                remote: Arc::default(),
            };
        }

        Self::new(Arc::new(InProcessTerminalBackend::new(terminal_service)))
    }

    pub fn backend(&self) -> Arc<dyn TerminalBackend> {
        let local = self.local_backend();
        match self.remote.get() {
            Some(router) if !router.is_empty() => {
                Arc::new(RoutingTerminalBackend::new(local, router.clone()))
            }
            _ => local,
        }
    }

    /// 只要本机后端（跳过远程会话路由）。
    pub fn local_backend(&self) -> Arc<dyn TerminalBackend> {
        self.inner
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .backend
            .clone()
    }

    pub fn kind(&self) -> TerminalBackendKind {
        self.inner
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .kind
    }

    pub fn try_enable_daemon(&self, client: TerminalDaemonClient) {
        let backend = Arc::new(DaemonTerminalBackend::new(client.clone()));
        self.install_daemon_backend(client, backend);
    }

    fn install_daemon_backend(
        &self,
        client: TerminalDaemonClient,
        backend: Arc<dyn TerminalBackend>,
    ) {
        let mut inner = self
            .inner
            .write()
            .unwrap_or_else(|error| error.into_inner());
        inner.backend = backend;
        inner.kind = TerminalBackendKind::Daemon;
        inner.daemon_client = Some(client);
    }

    /// 恢复期待复用的是其他设备上的会话（docs/111）：只在对端接回，**绝不**回落到本机新建
    /// ——请求里的项目路径是对端路径，在本机启动会落到错误目录甚至不存在的目录。
    fn reattach_remote_session(
        &self,
        request: &CreateSessionRequest,
    ) -> AppResult<Option<CreatedTerminalSession>> {
        let Some(expected) = request.expected_saved_session_id.as_deref() else {
            return Ok(None);
        };
        let Some(router) = self.remote.get() else {
            return Ok(None);
        };
        let Some(remote) = router.backend_for_session(expected) else {
            return Ok(None);
        };
        let alive = remote
            .get_session_status(expected)?
            .is_some_and(|status| !status.status.is_terminal());
        if !alive {
            router.unregister(expected);
            return Err(crate::utils::AppError::from(
                "The session on the remote device has ended",
            ));
        }
        Ok(Some(CreatedTerminalSession {
            session_id: expected.to_string(),
            backend: self.backend(),
            reused_existing: true,
            resolved_model_id: request.model_id.clone(),
            resolved_account_id: request.provider_account_id.clone(),
            resolved_provider_id: request.provider_id.clone(),
        }))
    }

    /// 创建会话，daemon 掉线时自动重连并重试一次。
    ///
    /// **所有创建入口都该走这里**，而不是各自 `backend().create_session()`。
    /// 实测教训：自愈最初只补在 Tauri 命令 `create_terminal_session` 上，
    /// 而 orchestrator（REST/MCP launch_task）与 Runner 各有自己的调用点，
    /// 于是 `ctl launch` 在 daemon 已死时依然 `connection timed out` ——
    /// 补在调用点就必然漏，必须落在共同层。
    ///
    /// 判据不是错误文本（脆且随平台/语言变），而是失败后探一次健康：
    /// 健康 = 业务错误原样抛出；不健康 = 真掉线，重连后用新 backend 重试。
    fn create_session_recovering(
        &self,
        request: CreateSessionRequest,
        recover_if_down: impl FnOnce(Option<&TerminalDaemonClient>) -> Option<RecoveredTerminalDaemon>,
        on_recovered: impl FnOnce(&TerminalDaemonClient),
    ) -> AppResult<CreatedTerminalSession> {
        if let Some(created) = self.reattach_remote_session(&request)? {
            return Ok(created);
        }
        let initial_backend = self.backend();
        match initial_backend.create_session_with_outcome(request.clone()) {
            Ok(outcome) => Ok(CreatedTerminalSession {
                session_id: outcome.session_id,
                backend: initial_backend,
                reused_existing: outcome.reused_existing,
                resolved_model_id: outcome.resolved_model_id,
                resolved_account_id: outcome.resolved_account_id,
                resolved_provider_id: outcome.resolved_provider_id,
            }),
            Err(error) if self.kind() != TerminalBackendKind::Daemon => Err(error),
            Err(error) => {
                let current_client = self.daemon_client();
                let Some(recovered) = recover_if_down(current_client.as_ref()) else {
                    return Err(error);
                };
                warn!(error = %error, "terminal daemon reconnected; retrying session creation once");
                self.install_daemon_backend(recovered.client.clone(), recovered.backend.clone());
                on_recovered(&recovered.client);
                let outcome = recovered.backend.create_session_with_outcome(request)?;
                Ok(CreatedTerminalSession {
                    session_id: outcome.session_id,
                    backend: recovered.backend,
                    reused_existing: outcome.reused_existing,
                    resolved_model_id: outcome.resolved_model_id,
                    resolved_account_id: outcome.resolved_account_id,
                    resolved_provider_id: outcome.resolved_provider_id,
                })
            }
        }
    }

    /// 统一的生产创建入口。daemon 健康时业务错误原样返回；掉线时只重连并重试一次。
    pub fn create_session_with_recovery(
        &self,
        app_handle: &tauri::AppHandle,
        mut request: CreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.recheck_daemon_upgrade_before_create(app_handle);
        if self.kind() == TerminalBackendKind::Daemon {
            pin_effective_yolo_from_app(app_handle, &mut request);
        }
        trust_registered_claude_directories(app_handle, &request);
        let ssh_password = load_ssh_connection_password(app_handle, &request)?;
        // 供应商密钥和 SSH 密码走同一条路：主程序读钥匙串，推给 daemon 的内存。
        let provider_secrets = if self.kind() == TerminalBackendKind::Daemon {
            load_provider_launch_secrets(app_handle, &request)?
        } else {
            None
        };
        // docs/117：这次该走脱敏网关时，先确认 daemon 支持并已看到开关——旧 daemon / 旧设置
        // 会悄悄直连上游，必须在建会话之前拒绝（失败关闭）。in-process 后端由 create_session 自己判。
        let requires_redact_gateway = self.kind() == TerminalBackendKind::Daemon
            && launch_requires_redact_gateway(app_handle, &request);
        if let Some(client) = self.daemon_client() {
            sync_ssh_password(&client, ssh_password.as_ref())?;
            sync_provider_secrets(&client, provider_secrets.as_ref())?;
            client.ensure_redact_gateway(requires_redact_gateway)?;
        }
        let recovery_ssh_password = ssh_password.clone();
        let recovery_provider_secrets = provider_secrets.clone();
        self.create_session_recovering(
            request,
            |current_client| {
                if current_client.is_some_and(|client| client.health().is_ok()) {
                    return None;
                }

                let app_paths = app_handle.try_state::<Arc<crate::utils::AppPaths>>()?;
                let settings = app_handle.try_state::<Arc<crate::services::SettingsService>>()?;
                let resource_dir = app_handle.path().resource_dir().ok();
                let config_path = settings.config_path().to_path_buf();
                match TerminalDaemonLifecycle::reconnect_throttled(
                    app_paths.inner().as_ref(),
                    resource_dir.as_deref(),
                    &config_path,
                ) {
                    Ok(client) => {
                        // 重连后的 daemon 同样要过脱敏网关预检；不过就不重试（失败关闭，报原错误）。
                        if let Err(error) = client.ensure_redact_gateway(requires_redact_gateway) {
                            warn!(error = %error, "recovered daemon failed the redact gateway precheck");
                            return None;
                        }
                        Some(RecoveredTerminalDaemon::from_client(client))
                    }
                    Err(error) => {
                        warn!(error = %error, "terminal daemon reconnect failed");
                        None
                    }
                }
            },
            |client| {
                if let Err(error) = sync_ssh_password(client, recovery_ssh_password.as_ref()) {
                    warn!(error = %error, "failed to synchronize SSH password after daemon recovery");
                }
                if let Err(error) =
                    sync_provider_secrets(client, recovery_provider_secrets.as_ref())
                {
                    warn!(error = %error, "failed to synchronize provider secrets after daemon recovery");
                }
                if let Some(control_link) = app_handle.try_state::<Arc<TerminalDaemonControlLink>>()
                {
                    control_link.replace_client(client.clone());
                } else {
                    warn!("terminal daemon recovered before control link manager was available");
                }
                restart_web_access_for_daemon(app_handle, client.addr());
            },
        )
    }

    fn recheck_daemon_upgrade_before_create(&self, app_handle: &tauri::AppHandle) {
        if self.kind() != TerminalBackendKind::Daemon {
            return;
        }
        // Tauri commands and orchestrator launches may create PTYs concurrently. Only one caller
        // may retire/start the shared daemon; after waiting, re-read the client so a follower checks
        // the replacement instead of shutting down the old daemon a second time.
        let _upgrade_guard = self
            .daemon_upgrade_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.kind() != TerminalBackendKind::Daemon {
            return;
        }
        let Some(current_client) = self.daemon_client() else {
            return;
        };
        let Some(app_paths) = app_handle.try_state::<Arc<crate::utils::AppPaths>>() else {
            return;
        };
        let Some(settings) = app_handle.try_state::<Arc<crate::services::SettingsService>>() else {
            return;
        };
        let control_link = app_handle.try_state::<Arc<TerminalDaemonControlLink>>();
        let current_desktop_connected = control_link
            .as_ref()
            .is_some_and(|link| link.is_connected());
        let resource_dir = app_handle.path().resource_dir().ok();
        match TerminalDaemonLifecycle::recheck_upgrade_before_create(
            app_paths.inner().as_ref(),
            resource_dir.as_deref(),
            settings.config_path(),
            &current_client,
            current_desktop_connected,
        ) {
            Ok(Some(replacement)) => {
                self.try_enable_daemon(replacement.clone());
                let replacement_addr = replacement.addr().to_string();
                if let Some(control_link) = control_link {
                    control_link.replace_client(replacement);
                }
                restart_web_access_for_daemon(app_handle, &replacement_addr);
                info!("terminal daemon upgraded after sessions reached zero");
            }
            Ok(None) => {}
            Err(error) => {
                warn!(error = %error, "terminal daemon upgrade recheck failed; using current daemon");
            }
        }
    }

    /// daemon 模式下的 client（in-process 时为 None）
    pub fn daemon_client(&self) -> Option<TerminalDaemonClient> {
        self.inner
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .daemon_client
            .clone()
    }
}

/// 只处理本地 Claude 会话；任何失败都不影响启动，最坏情况是 CLI 照常弹一次确认。
fn trust_registered_claude_directories(
    app_handle: &tauri::AppHandle,
    request: &CreateSessionRequest,
) {
    let is_claude = request.launch_claude || matches!(request.cli_tool, CliTool::Claude);
    if !is_claude || request.ssh.is_some() || request.wsl.is_some() {
        return;
    }
    let settings = app_handle.state::<Arc<SettingsService>>().get_settings();
    if !settings.terminal.auto_trust_registered_projects {
        return;
    }
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let workspaces = match app_handle
        .state::<Arc<WorkspaceService>>()
        .list_workspaces()
    {
        Ok(workspaces) => workspaces,
        Err(error) => {
            warn!(error = %error, "Skipping Claude auto-trust: cannot list workspaces");
            return;
        }
    };
    let registered: Vec<PathBuf> = workspaces
        .iter()
        .flat_map(|workspace| {
            let projects = workspace
                .projects
                .iter()
                .map(|project| PathBuf::from(&project.path));
            projects.chain(workspace.path.iter().map(PathBuf::from))
        })
        .collect();

    let keys: Vec<String> = [
        request.launch_cwd.as_deref(),
        request.workspace_path.as_deref(),
        Some(request.project_path.as_str()),
    ]
    .into_iter()
    .flatten()
    .map(Path::new)
    .filter(|path| claude_trust_service::is_registered(path, &registered))
    .flat_map(claude_trust_service::trust_keys_for)
    .collect();
    if keys.is_empty() {
        return;
    }

    let mut config_dirs: Vec<PathBuf> = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    let providers = app_handle.state::<Arc<ProviderService>>();
    let provider = request
        .provider_id
        .as_deref()
        .and_then(|id| providers.get_provider(id))
        .or_else(|| providers.get_default_provider_for_cli("claude"));
    // 这条供应商下所有 Claude 登录账号的目录（各自有一份 .claude.json）。
    config_dirs.extend(provider.into_iter().flat_map(|provider| {
        provider
            .accounts
            .iter()
            .filter(|account| account.cli_tool.as_deref() == Some("claude"))
            .filter_map(|account| account.login_dir().map(PathBuf::from))
            .collect::<Vec<_>>()
    }));

    for file in claude_trust_service::existing_config_files(&home, &config_dirs) {
        match claude_trust_service::ensure_trusted(&file, &keys) {
            Ok(TrustWriteOutcome::Written) => {
                info!(config = %file.display(), "Recorded Claude directory trust");
            }
            Ok(TrustWriteOutcome::AlreadyTrusted) => {}
            Ok(TrustWriteOutcome::LockBusy) => {
                warn!(config = %file.display(), "Skipped Claude auto-trust: config is locked");
            }
            Err(error) => {
                warn!(config = %file.display(), error = %error, "Skipped Claude auto-trust");
            }
        }
    }
}

fn load_ssh_connection_password(
    app_handle: &tauri::AppHandle,
    request: &CreateSessionRequest,
) -> AppResult<Option<(String, String)>> {
    let Some(ssh) = request.ssh.as_ref() else {
        return Ok(None);
    };
    if ssh.auth_method != Some(AuthMethod::Password) {
        return Ok(None);
    }
    let Some(machine_id) = ssh
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    else {
        return Ok(None);
    };
    let Some(machine_service) = app_handle.try_state::<Arc<SshMachineService>>() else {
        return Ok(None);
    };
    Ok(machine_service
        .load_connection_password(machine_id)?
        .map(|password| (machine_id.to_string(), password)))
}

/// 这次启动要用的供应商密钥（钥匙串条目名 → 明文）。`None` = 不是托管启动。
///
/// 解析用的是主程序里那份 `TerminalService`（与 daemon 同一套规则），只读钥匙串、不建会话。
/// 读不到（条目丢失、用户拒绝授权）直接报错：不带着空密钥启动。
fn load_provider_launch_secrets(
    app_handle: &tauri::AppHandle,
    request: &CreateSessionRequest,
) -> AppResult<Option<HashMap<String, String>>> {
    let Some(terminal_service) = app_handle.try_state::<Arc<TerminalService>>() else {
        return Ok(None);
    };
    terminal_service
        .launch_provider_secret_entries(request)
        .map_err(|error| {
            error
                .downcast_ref::<AppError>()
                .cloned()
                .unwrap_or_else(|| AppError::from(error))
        })
}

fn sync_provider_secrets(
    client: &TerminalDaemonClient,
    secrets: Option<&HashMap<String, String>>,
) -> AppResult<()> {
    let Some(entries) = secrets else {
        return Ok(());
    };
    if client.set_temporary_provider_secrets(entries)? {
        return Ok(());
    }
    // 旧 daemon（会话还活着、换代被推迟）读不懂新格式的 providers.json：显式指定的
    // 供应商会报「没有可用配置」，默认供应商则会被静默当成原生登录。宁可明确失败。
    Err(AppError::coded(
        "DAEMON_PROVIDER_ACCOUNTS_UNSUPPORTED",
        "The running terminal daemon predates provider accounts and cannot launch with a managed provider; close the existing sessions (or restart CC-Panes) so the daemon can be replaced",
    ))
}

fn launch_requires_redact_gateway(
    app_handle: &tauri::AppHandle,
    request: &CreateSessionRequest,
) -> bool {
    app_handle
        .try_state::<Arc<TerminalService>>()
        .is_some_and(|service| service.launch_requires_redact_gateway(request))
}

/// daemon 换了之后让随附 web 服务跟上（它只在启动时读一次 manifest）。
///
/// 放到后台线程：调用点在「创建会话」路径上且可能握着升级锁，而重启要等旧 web 进程
/// 退出（最长 3s 宽限期）再探测新进程是否起得来。失败只告警——桌面自己的终端不受影响。
fn restart_web_access_for_daemon(app_handle: &tauri::AppHandle, daemon_addr: &str) {
    let app_handle = app_handle.clone();
    let daemon_addr = daemon_addr.to_string();
    let spawned = std::thread::Builder::new()
        .name("cc-panes-web-follow-daemon".to_string())
        .spawn(move || {
            let (Some(web_access), Some(app_paths), Some(settings)) = (
                app_handle.try_state::<Arc<crate::services::WebAccessLifecycle>>(),
                app_handle.try_state::<Arc<AppPaths>>(),
                app_handle.try_state::<Arc<crate::services::SettingsService>>(),
            ) else {
                return;
            };
            let all_settings = settings.get_settings();
            let resource_dir = app_handle.path().resource_dir().ok();
            if let Err(error) = web_access.restart_if_daemon_changed(
                app_paths.inner().as_ref(),
                resource_dir.as_deref(),
                &all_settings.web_access,
                all_settings.terminal.daemon_enabled,
                &daemon_addr,
            ) {
                warn!(error = %error, "failed to restart Web access server after terminal daemon change");
            }
        });
    if let Err(error) = spawned {
        warn!(error = %error, "failed to spawn Web access restart thread after terminal daemon change");
    }
}

fn sync_ssh_password(
    client: &TerminalDaemonClient,
    credentials: Option<&(String, String)>,
) -> AppResult<()> {
    if let Some((machine_id, password)) = credentials {
        client.set_temporary_ssh_password(machine_id, password)?;
    }
    Ok(())
}

fn daemon_client_from_env(app_paths: &AppPaths) -> Option<TerminalDaemonClient> {
    let explicit_manifest = std::env::var("CCPANES_TERMINAL_DAEMON_MANIFEST")
        .ok()
        .filter(|path| !path.trim().is_empty());
    let manifest_path = match explicit_manifest {
        Some(path) => std::path::PathBuf::from(path),
        None if terminal_daemon_enabled() => app_paths.runtime_dir().join("daemon-manifest.json"),
        None => return None,
    };

    match TerminalDaemonClient::from_manifest_path(&manifest_path) {
        Ok(client) => {
            if let Err(error) = client.health() {
                warn!(
                    manifest = %manifest_path.display(),
                    error = %error,
                    "terminal daemon manifest found but health probe failed; using in-process backend"
                );
                return None;
            }
            if let Err(error) = client.status() {
                warn!(
                    manifest = %manifest_path.display(),
                    error = %error,
                    "terminal daemon manifest found but status probe failed; using in-process backend"
                );
                return None;
            }
            info!(
                manifest = %manifest_path.display(),
                "using terminal daemon backend"
            );
            Some(client)
        }
        Err(error) => {
            warn!(
                manifest = %manifest_path.display(),
                error = %error,
                "terminal daemon manifest not usable; using in-process backend"
            );
            None
        }
    }
}

/// 常驻 daemon 跨桌面重启存活，手里那份 `LaunchProfileService` 可能是好几天前的；
/// 旧 daemon 二进制更不会热重载。请求没显式指定 YOLO（None = 跟随运行配置）时，
/// 用桌面端自己的（最新的）运行配置把「实际生效的 YOLO」算出来写死在请求里，
/// 这样即便 daemon 的列表过期，YOLO 也和用户在「运行配置」里看到的一致。
/// 只动 `yolo_mode` 一个字段；其余仍由 daemon 按 profile 解析。
fn pin_effective_yolo_from_app(app_handle: &tauri::AppHandle, request: &mut CreateSessionRequest) {
    if request.yolo_mode.is_some() {
        return;
    }
    let Some(launch_profiles) = app_handle.try_state::<Arc<LaunchProfileService>>() else {
        return;
    };
    let workspace = request.workspace_name.as_deref().and_then(|name| {
        app_handle
            .try_state::<Arc<WorkspaceService>>()
            .and_then(|service| service.get_workspace(name).ok())
    });
    launch_profiles.pin_effective_yolo_mode(request, workspace.as_ref());
}

fn terminal_daemon_enabled() -> bool {
    std::env::var("CCPANES_TERMINAL_DAEMON")
        .ok()
        .is_some_and(|value| is_truthy_daemon_flag(&value))
}

fn is_truthy_daemon_flag(value: &str) -> bool {
    matches!(value, "1" | "true" | "TRUE" | "yes" | "YES")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::models::{CliTool, CreateSessionRequest, TerminalReplaySnapshot};
    use crate::services::terminal_service::SessionOutput;
    use crate::services::{SessionStatusInfo, TerminalBackend};
    use crate::utils::{AppError, AppResult};
    use cc_panes_core::models::LaunchProviderSelection;

    use super::*;

    struct MockBackend;

    struct FailingBackend {
        calls: Arc<AtomicUsize>,
        message: &'static str,
    }

    impl TerminalBackend for MockBackend {
        fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
            Ok("mock-session".to_string())
        }

        fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
            Ok(())
        }

        fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
            Ok(())
        }

        fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
            Ok(())
        }

        fn kill(&self, _session_id: &str) -> AppResult<()> {
            Ok(())
        }

        fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
            Ok(Vec::new())
        }

        fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
            Ok(None)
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
            Ok(None)
        }
    }

    impl TerminalBackend for FailingBackend {
        fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(AppError::from(self.message))
        }

        fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
            Ok(())
        }

        fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
            Ok(())
        }

        fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
            Ok(())
        }

        fn kill(&self, _session_id: &str) -> AppResult<()> {
            Ok(())
        }

        fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
            Ok(Vec::new())
        }

        fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
            Ok(None)
        }

        fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
            Ok(SessionOutput {
                exited: None,
                retained: None,
                session_id: session_id.to_string(),
                lines: Vec::new(),
            })
        }

        fn get_session_replay_snapshot(
            &self,
            _session_id: &str,
        ) -> AppResult<Option<TerminalReplaySnapshot>> {
            Ok(None)
        }
    }

    fn test_request() -> CreateSessionRequest {
        CreateSessionRequest {
            launch_cwd: None,
            launch_id: None,
            project_path: "/tmp/project".to_string(),
            cols: 80,
            rows: 24,
            workspace_name: None,
            provider_id: None,
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::None,
            launch_profile_id: None,
            workspace_path: None,
            workspace_snapshot_id: None,
            origin_layout_id: None,
            origin_tab_id: None,
            origin_terminal_pane_id: None,
            expected_saved_session_id: None,
            launch_claude: false,
            cli_tool: CliTool::None,
            resume_id: None,
            skip_mcp: true,
            append_system_prompt: None,
            initial_prompt: None,
            yolo_mode: None,
            adapter_options: None,
            extra_env: None,
            ssh: None,
            wsl: None,
        }
    }

    fn daemon_state(backend: Arc<dyn TerminalBackend>) -> TerminalBackendState {
        TerminalBackendState {
            inner: Arc::new(RwLock::new(TerminalBackendStateInner {
                backend,
                kind: TerminalBackendKind::Daemon,
                daemon_client: Some(TerminalDaemonClient::new("127.0.0.1:1", "old-token")),
            })),
            daemon_upgrade_lock: Arc::new(Mutex::new(())),
            remote: Arc::default(),
        }
    }

    fn launch_profiles_with(
        profiles: serde_json::Value,
    ) -> (tempfile::TempDir, LaunchProfileService) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("launch-profiles.json");
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({ "profiles": profiles })).unwrap(),
        )
        .unwrap();
        let service = LaunchProfileService::new(path);
        (root, service)
    }

    fn profile(id: &str, cli: &str, yolo: bool, is_default: bool) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": id, "targetTools": [cli], "yoloMode": yolo,
            "isDefault": is_default,
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
        })
    }

    #[test]
    fn pin_effective_yolo_uses_desktop_default_profile_for_quick_start() {
        // 复现事故：「开始」快捷按钮既不带 launchProfileId 也不带 yoloMode。
        let (_root, profiles) = launch_profiles_with(serde_json::json!([
            profile("agy-default", "antigravity", true, true),
            profile("claude-default", "claude", false, true),
        ]));
        let mut request = test_request();
        request.cli_tool = CliTool::Antigravity;
        profiles.pin_effective_yolo_mode(&mut request, None);
        assert_eq!(request.yolo_mode, Some(true));

        let mut request = test_request();
        request.cli_tool = CliTool::Claude;
        profiles.pin_effective_yolo_mode(&mut request, None);
        assert_eq!(request.yolo_mode, Some(false));
    }

    #[test]
    fn pin_effective_yolo_respects_explicit_override_and_plain_shell() {
        let (_root, profiles) = launch_profiles_with(serde_json::json!([profile(
            "agy-default",
            "antigravity",
            true,
            true
        ),]));
        let mut request = test_request();
        request.cli_tool = CliTool::Antigravity;
        request.yolo_mode = Some(false);
        profiles.pin_effective_yolo_mode(&mut request, None);
        assert_eq!(
            request.yolo_mode,
            Some(false),
            "explicit per-launch override wins"
        );

        let mut request = test_request();
        profiles.pin_effective_yolo_mode(&mut request, None);
        assert_eq!(request.yolo_mode, None, "plain shell is left to the daemon");
    }

    #[test]
    fn pin_effective_yolo_follows_explicit_profile_and_falls_back_to_false() {
        let (_root, profiles) = launch_profiles_with(serde_json::json!([
            profile("agy-default", "antigravity", false, true),
            profile("agy-yolo", "antigravity", true, false),
        ]));
        let mut request = test_request();
        request.cli_tool = CliTool::Antigravity;
        request.launch_profile_id = Some("agy-yolo".to_string());
        profiles.pin_effective_yolo_mode(&mut request, None);
        assert_eq!(request.yolo_mode, Some(true));

        // 没有任何匹配的配置：与 daemon 口径一致，YOLO = false（不留给可能过期的 daemon 去猜）。
        let mut request = test_request();
        request.cli_tool = CliTool::Codex;
        profiles.pin_effective_yolo_mode(&mut request, None);
        assert_eq!(request.yolo_mode, Some(false));
    }

    #[test]
    fn terminal_backend_state_preserves_backend_trait_object() {
        let state = TerminalBackendState::new(Arc::new(MockBackend));

        let output = state
            .backend()
            .get_session_output("session-1", 10)
            .expect("output");

        assert_eq!(output.session_id, "session-1");
        assert_eq!(output.lines, vec!["ready"]);
    }

    #[test]
    fn daemon_flag_parser_accepts_only_explicit_truthy_values() {
        assert!(is_truthy_daemon_flag("1"));
        assert!(is_truthy_daemon_flag("true"));
        assert!(is_truthy_daemon_flag("TRUE"));
        assert!(is_truthy_daemon_flag("yes"));
        assert!(is_truthy_daemon_flag("YES"));
        assert!(!is_truthy_daemon_flag("0"));
        assert!(!is_truthy_daemon_flag("false"));
        assert!(!is_truthy_daemon_flag(""));
    }

    #[test]
    fn terminal_backend_state_can_switch_to_daemon_backend() {
        let state = TerminalBackendState::new(Arc::new(MockBackend));
        assert_eq!(state.kind(), TerminalBackendKind::InProcess);

        state.try_enable_daemon(TerminalDaemonClient::new("127.0.0.1:1", "token"));

        assert_eq!(state.kind(), TerminalBackendKind::Daemon);
    }

    #[test]
    fn recovery_declined_returns_original_business_error() {
        let calls = Arc::new(AtomicUsize::new(0));
        let state = daemon_state(Arc::new(FailingBackend {
            calls: calls.clone(),
            message: "business error",
        }));
        let recovery_checks = AtomicUsize::new(0);

        let error = state
            .create_session_recovering(
                test_request(),
                |_| {
                    recovery_checks.fetch_add(1, Ordering::SeqCst);
                    None
                },
                |_| {},
            )
            .err()
            .expect("business error must be preserved");

        assert!(error.to_string().contains("business error"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(recovery_checks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn outage_retries_once_and_returns_the_recovered_backend() {
        let first_calls = Arc::new(AtomicUsize::new(0));
        let state = daemon_state(Arc::new(FailingBackend {
            calls: first_calls.clone(),
            message: "daemon down",
        }));
        let recovered_backend: Arc<dyn TerminalBackend> = Arc::new(MockBackend);
        let expected_backend = recovered_backend.clone();
        let recovery_calls = AtomicUsize::new(0);

        let created = state
            .create_session_recovering(
                test_request(),
                |_| {
                    recovery_calls.fetch_add(1, Ordering::SeqCst);
                    Some(RecoveredTerminalDaemon {
                        client: TerminalDaemonClient::new("127.0.0.1:2", "new-token"),
                        backend: recovered_backend,
                    })
                },
                |_| {},
            )
            .expect("recovered session");

        assert_eq!(created.session_id, "mock-session");
        assert!(Arc::ptr_eq(&created.backend, &expected_backend));
        assert!(Arc::ptr_eq(&state.backend(), &expected_backend));
        assert_eq!(state.daemon_client().unwrap().addr(), "127.0.0.1:2");
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn recovered_backend_failure_is_not_retried_again() {
        let first_calls = Arc::new(AtomicUsize::new(0));
        let recovered_calls = Arc::new(AtomicUsize::new(0));
        let state = daemon_state(Arc::new(FailingBackend {
            calls: first_calls.clone(),
            message: "daemon down",
        }));
        let recovered_backend: Arc<dyn TerminalBackend> = Arc::new(FailingBackend {
            calls: recovered_calls.clone(),
            message: "retry failed",
        });
        let recovery_calls = AtomicUsize::new(0);
        let control_link_updates = AtomicUsize::new(0);

        let error = state
            .create_session_recovering(
                test_request(),
                |_| {
                    recovery_calls.fetch_add(1, Ordering::SeqCst);
                    Some(RecoveredTerminalDaemon {
                        client: TerminalDaemonClient::new("127.0.0.1:2", "new-token"),
                        backend: recovered_backend,
                    })
                },
                |_| {
                    control_link_updates.fetch_add(1, Ordering::SeqCst);
                },
            )
            .err()
            .expect("second failure must be returned");

        assert!(error.to_string().contains("retry failed"));
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(recovered_calls.load(Ordering::SeqCst), 1);
        assert_eq!(recovery_calls.load(Ordering::SeqCst), 1);
        assert_eq!(control_link_updates.load(Ordering::SeqCst), 1);
    }
}
