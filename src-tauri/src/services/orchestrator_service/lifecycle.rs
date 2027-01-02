//! 编排服务生命周期：监听绑定决策（loopback / 0.0.0.0、WSL 信号）、固定端口绑定与重试、
//! `OrchestratorStatus` 状态与 `orchestrator-status-changed` 事件。
use super::*;

// 绑定决策的纯函数部分在 core（daemon 宿主共用，docs/123 §3.2 第 3 条）。
use cc_panes_core::utils::orchestrator_bind;
#[cfg(test)]
pub(super) use cc_panes_core::utils::orchestrator_bind::parse_wsl_networking_mirrored;
pub use cc_panes_core::utils::orchestrator_bind::OrchestratorBindDecision;
pub(super) use cc_panes_core::utils::orchestrator_bind::{decide_bind, wsl_networking_mirrored};

/// 按设置解析 orchestrator 绑定地址。auto 模式：
/// - 无 WSL 使用信号 → 回环
/// - 有 WSL 信号且 WSL 为 mirrored 网络 → 回环（mirrored 下 WSL 访问 127.0.0.1 直达宿主，
///   当前 WSL MCP URL 注入本就是 127.0.0.1，见 wsl_codex::resolve_reachable_wsl_windows_host）
/// - 有 WSL 信号且 NAT/未知网络 → 0.0.0.0（保持旧行为；NAT 下注入的 127.0.0.1 URL 本身不可达，
///   属既有问题，此处宁开勿关）
pub fn resolve_bind_decision(
    settings_service: &SettingsService,
    workspace_service: &WorkspaceService,
    launch_history_service: &LaunchHistoryService,
) -> OrchestratorBindDecision {
    resolve_bind_exposure(settings_service, workspace_service, launch_history_service).decision
}

/// [`resolve_bind_decision`] 再叠加 `orchestrator.allowRemoteCallers`：开且原本只绑回环时改绑
/// 0.0.0.0，并给出来源地址策略（非回环只认 `/mcp` 访客令牌）。开关关时决策与旧行为相同。
pub fn resolve_bind_exposure(
    settings_service: &SettingsService,
    workspace_service: &WorkspaceService,
    launch_history_service: &LaunchHistoryService,
) -> orchestrator_bind::RemoteCallerExposure {
    let orchestrator = settings_service.get_settings().orchestrator;
    let base = resolve_base_bind_decision(
        &orchestrator.bind_mode,
        workspace_service,
        launch_history_service,
    );
    orchestrator_bind::expose_for_remote_callers(base, orchestrator.allow_remote_callers)
}

fn resolve_base_bind_decision(
    mode: &str,
    workspace_service: &WorkspaceService,
    launch_history_service: &LaunchHistoryService,
) -> OrchestratorBindDecision {
    let mode = mode.to_string();
    let mirrored = wsl_networking_mirrored();
    let wsl_signal = if mode == "auto" {
        Some(wsl_usage_detected(
            workspace_service,
            launch_history_service,
        ))
    } else {
        None
    };
    decide_bind(&mode, wsl_signal, mirrored)
}

/// WSL 使用信号：Ok(Some(描述)) 命中，Ok(None) 未命中，Err 读取失败
pub(super) fn wsl_usage_detected(
    workspace_service: &WorkspaceService,
    launch_history_service: &LaunchHistoryService,
) -> Result<Option<String>, String> {
    let workspaces = workspace_service.list_workspaces()?;
    if let Some(signal) = orchestrator_bind::workspace_wsl_signal(&workspaces) {
        return Ok(Some(signal));
    }
    let records = launch_history_service.list(orchestrator_bind::WSL_SIGNAL_RECENT_LAUNCHES)?;
    if orchestrator_bind::recent_launches_signal_wsl(
        records.iter().map(|record| record.runtime_kind.as_str()),
    ) {
        return Ok(Some("launch history".to_string()));
    }
    Ok(None)
}

/// 决定本次要监听的端口：默认固定端口，`CC_PANES_ORCHESTRATOR_PORT` 是逃生阀。
///
/// 逃生阀非法（含 `0`）时报错并退回固定端口——绝不静默走 OS 随机分配。
pub(super) fn decide_port() -> u16 {
    let raw = std::env::var(orchestrator_manifest::ORCHESTRATOR_PORT_ENV).ok();
    match orchestrator_manifest::resolve_orchestrator_port(raw.as_deref()) {
        Ok(port) => {
            if port != orchestrator_manifest::ORCHESTRATOR_FIXED_PORT {
                info!(
                    "[orchestrator] port overridden to {} via {}",
                    port,
                    orchestrator_manifest::ORCHESTRATOR_PORT_ENV
                );
            }
            port
        }
        Err(message) => {
            error!(
                "[orchestrator] {}；本次退回固定端口 {}",
                message,
                orchestrator_manifest::ORCHESTRATOR_FIXED_PORT
            );
            orchestrator_manifest::ORCHESTRATOR_FIXED_PORT
        }
    }
}

#[cfg(not(windows))]
pub(super) fn bind_non_inheritable_listener(
    addr: SocketAddr,
) -> std::io::Result<tokio::net::TcpListener> {
    let listener = std::net::TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(listener)
}

#[cfg(windows)]
pub(super) fn bind_non_inheritable_listener(
    addr: SocketAddr,
) -> std::io::Result<tokio::net::TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};

    // Socket::new uses WSASocketW with OVERLAPPED and NO_HANDLE_INHERIT on Windows.
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(socket.into())
}

/// 绑定固定端口。**失败不回退 `:0`**——端口一漂移，已运行 CLI 会话的 MCP client
/// （只在进程启动时解析一次端点）会永久失联，静默换端口比起不来更难排查。
pub(super) fn bind_fixed_port(
    bind_host: &str,
    port: u16,
) -> Result<tokio::net::TcpListener, String> {
    let addr = format!("{bind_host}:{port}")
        .parse::<SocketAddr>()
        .map_err(|error| format!("无效监听地址 {bind_host}:{port}（{error}）"))?;
    bind_non_inheritable_listener(addr).map_err(|error| {
        format!(
            "无法绑定 {bind_host}:{port}（{error}）。本构建为 {build}，固定端口 {fixed}。排查：\
                 1) 是否已有另一个同类型（{build}）的 CC-Panes 实例在跑——dev 与 release 端口本就错开，\
                 只有同类型重复启动才会撞；\
                 2) `netstat -ano | findstr :{port}`（Windows）/ `lsof -i :{port}`（macOS/Linux）看占用进程；\
                 3) 确实被别的程序长期占用时，设 {env}=<另一个确定端口> 后重启应用\
                 （不要填 0，那是 OS 随机分配，会让已运行的 CLI 会话重启后永久失联）。\
                 macOS 上还需确认系统设置 > 隐私与安全性 > 防火墙已放行本应用。",
            build = if cfg!(debug_assertions) {
                "dev"
            } else {
                "release"
            },
            fixed = orchestrator_manifest::ORCHESTRATOR_FIXED_PORT,
            env = orchestrator_manifest::ORCHESTRATOR_PORT_ENV,
        )
    })
}

pub const ORCHESTRATOR_STATUS_CHANGED_EVENT: &str = ports::events::STATUS_CHANGED;

// The inherited-socket root cause is fixed. These retries only cover a short-lived
// third-party port conflict: five attempts over 15 seconds keep recovery bounded
// while leaving enough time for a user or updater to release the fixed port.
pub(super) const ORCHESTRATOR_BIND_RETRY_DELAYS_MS: [u64; 4] = [1_000, 2_000, 4_000, 8_000];
pub(super) const ORCHESTRATOR_BIND_MAX_ATTEMPTS: u32 =
    ORCHESTRATOR_BIND_RETRY_DELAYS_MS.len() as u32 + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OrchestratorLifecycle {
    Binding,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorStatus {
    pub port: Option<u16>,
    pub bind: Option<OrchestratorBindDecision>,
    pub lifecycle: OrchestratorLifecycle,
    pub attempt: Option<u32>,
    pub last_error: Option<String>,
    pub next_retry_at: Option<u64>,
}

impl Default for OrchestratorStatus {
    fn default() -> Self {
        Self {
            port: None,
            bind: None,
            lifecycle: OrchestratorLifecycle::Binding,
            attempt: None,
            last_error: None,
            next_retry_at: None,
        }
    }
}

impl OrchestratorStatus {
    pub(super) fn begin_attempt(&mut self, attempt: u32) {
        self.port = None;
        self.lifecycle = OrchestratorLifecycle::Binding;
        self.attempt = Some(attempt);
        self.next_retry_at = None;
    }

    pub(super) fn record_bind_failure(&mut self, attempt: u32, message: String, now_ms: u64) {
        self.port = None;
        self.attempt = Some(attempt);
        self.last_error = Some(message);
        if attempt < ORCHESTRATOR_BIND_MAX_ATTEMPTS {
            self.lifecycle = OrchestratorLifecycle::Binding;
            self.next_retry_at = ORCHESTRATOR_BIND_RETRY_DELAYS_MS
                .get((attempt - 1) as usize)
                .map(|delay| now_ms.saturating_add(*delay));
        } else {
            self.lifecycle = OrchestratorLifecycle::Failed;
            self.next_retry_at = None;
        }
    }

    pub(super) fn mark_ready(&mut self, port: u16) {
        self.port = Some(port);
        self.lifecycle = OrchestratorLifecycle::Ready;
        self.attempt = None;
        self.last_error = None;
        self.next_retry_at = None;
    }

    pub(super) fn mark_failed(&mut self, message: String) {
        self.port = None;
        self.lifecycle = OrchestratorLifecycle::Failed;
        self.last_error = Some(message);
        self.next_retry_at = None;
    }
}

pub(super) fn update_orchestrator_status(
    status: &Arc<Mutex<OrchestratorStatus>>,
    ui: &dyn ports::OrchestratorUi,
    update: impl FnOnce(&mut OrchestratorStatus),
) {
    let snapshot = {
        let mut status = status.lock().unwrap_or_else(|error| error.into_inner());
        update(&mut status);
        status.clone()
    };
    if let Err(error) = ui.emit(ORCHESTRATOR_STATUS_CHANGED_EVENT, &snapshot) {
        warn!(error = %error, "failed to emit orchestrator status change");
    }
}

pub(super) async fn wait_for_bind_retry(
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    delay: std::time::Duration,
) -> bool {
    if *cancel_rx.borrow() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => true,
        changed = cancel_rx.changed() => changed.is_ok() && !*cancel_rx.borrow(),
    }
}

pub(super) async fn wait_for_orchestrator_shutdown(
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
}

pub(super) struct BindingLoopGuard {
    active: Arc<AtomicBool>,
}

impl BindingLoopGuard {
    pub(super) fn acquire(active: Arc<AtomicBool>) -> Option<Self> {
        active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self { active })
    }
}

impl Drop for BindingLoopGuard {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
    }
}

/// 生成随机 Bearer Token（32 字符 hex，密码学安全随机源）
pub(super) fn generate_token() -> String {
    use rand::rngs::OsRng;
    use rand::Rng;
    let bytes: [u8; 16] = OsRng.gen();
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;

/// [`OrchestratorService::start`] 与 [`OrchestratorService::ui_provider_state`] 共用的输入：
/// 组合根（`lib.rs` 的 `orchestrator_state_inputs`）从 Tauri 托管状态里取出来的服务。
pub struct OrchestratorStateInputs {
    pub local_terminal_service: Arc<TerminalService>,
    pub terminal_backend: Arc<TerminalBackendState>,
    pub session_restore_service: Arc<SessionRestoreService>,
    pub provider_service: Arc<ProviderService>,
    pub launch_profile_service: Arc<LaunchProfileService>,
    pub shared_mcp_service: Arc<SharedMcpService>,
    pub mcp_config_service: Arc<crate::services::McpConfigService>,
    pub project_service: Arc<ProjectService>,
    pub workspace_service: Arc<WorkspaceService>,
    pub ssh_machine_service: Arc<SshMachineService>,
    pub todo_service: Arc<TodoService>,
    pub memory_service: Arc<MemoryService>,
    pub task_binding_service: Arc<crate::services::TaskBindingService>,
    pub task_queue_service: Arc<TaskQueueService>,
    pub spec_service: Arc<SpecService>,
    pub skill_service: Arc<SkillService>,
    pub external_skill_registry: Arc<ExternalSkillRegistry>,
    pub launch_history_service: Arc<LaunchHistoryService>,
    pub history_watch_manager: Arc<cc_panes_core::services::HistoryWatchManager>,
    pub notification_service: Arc<NotificationService>,
    pub ccchan_service: Arc<CCChanService>,
    pub settings_service: Arc<SettingsService>,
    pub plan_archive_service: Arc<crate::services::PlanArchiveService>,
    pub runner_service: Arc<cc_panes_core::services::RunnerService>,
    pub dsh_service: Arc<cc_panes_core::services::DshService>,
    pub ai_panel_repo: Arc<cc_panes_core::repository::AiPanelRepository>,
    pub mcp_tool_call_stats_repo: Arc<cc_panes_core::repository::McpToolCallStatsRepository>,
    pub turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
    pub start_locks: Arc<StartLocks>,
    pub app_handle: AppHandle,
    pub app_paths: Arc<AppPaths>,
}

impl OrchestratorService {
    /// 启动 HTTP + MCP 服务器（在 tokio runtime 中运行）
    pub fn start(&self, inputs: OrchestratorStateInputs) -> Result<()> {
        let Some(binding_loop_guard) = BindingLoopGuard::acquire(self.binding_loop_active.clone())
        else {
            warn!("[orchestrator] binding loop already active; duplicate start ignored");
            return Ok(());
        };

        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        *self
            .cancel_tx
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(cancel_tx);
        let app_paths_for_config = inputs.app_paths.clone();

        let exposure = resolve_bind_exposure(
            &inputs.settings_service,
            &inputs.workspace_service,
            &inputs.launch_history_service,
        );
        let remote_peers = cc_panes_orchestrator::remote_access::RemotePeerPolicy {
            guest_only_remote: exposure.guest_only_remote,
        };
        let bind = exposure.decision;
        info!(
            "[orchestrator] bind decision: host={} mode={} ({}) guest_only_remote={}",
            bind.host, bind.mode, bind.reason, remote_peers.guest_only_remote
        );
        let (ui, notifier) = self.tauri_ui_ports(&inputs);
        update_orchestrator_status(&self.status, ui.as_ref(), |status| {
            status.bind = Some(bind.clone());
            status.port = None;
            status.lifecycle = OrchestratorLifecycle::Binding;
            status.attempt = None;
            status.last_error = None;
            status.next_retry_at = None;
        });
        let bind_host = bind.host;
        let desktop_late = ports::DesktopLateServices::from_tauri(&inputs.app_handle);
        let mut state = self.assemble_state(&inputs, ui, notifier, &desktop_late);
        state.remote_peers = remote_peers;

        // 状态机 listener：状态回写 + 通知，然后 worker report 补投（顺序见
        // `install_transition_listeners`）。
        install_transition_listeners(
            &state,
            inputs.turn_notify_registry.clone(),
            Arc::new(|task| {
                tauri::async_runtime::spawn(task);
            }),
        );
        // 退出事件丢了的顶层任务（应用 / daemon 当时没在跑）：等会话列表就绪后对账一次。
        let reconcile_state = state.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            cc_panes_orchestrator::service::binding_outcome::reconcile_top_level_tasks(
                &reconcile_state,
            )
            .await;
        });
        let app_handle = inputs.app_handle;

        // auto（route B S8a）：协调器交来的任期；默认 `desktop` 为 None，下面的守卫全是空操作。
        let host_term = self.take_host_term();
        let listen_port = self.listen_port;
        let token = self.token.current();
        let bridge_token = self.bridge_token.current();
        let started_at = self.started_at;
        let status = self.status.clone();
        let status_for_spawn_error = status.clone();
        let ui_for_status = state.ui.clone();
        let ui_for_spawn_error = ui_for_status.clone();

        // The setup thread must not wait through the whole backoff window: the WebView
        // needs to mount so users can see binding/failed state while retries continue.
        let spawn_result = std::thread::Builder::new()
            .name("cc-panes-orchestrator".to_string())
            .spawn(move || {
                let _binding_loop_guard = binding_loop_guard;
                info!("[orchestrator] Creating dedicated tokio runtime (2 worker threads)...");
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        info!("[orchestrator] Tokio runtime created successfully");
                        rt
                    }
                    Err(e) => {
                        error!("[orchestrator] Failed to create tokio runtime: {}", e);
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.mark_failed(format!("Orchestrator runtime 创建失败：{e}"))
                        });
                        return;
                    }
                };

                rt.block_on(async move {
                    let listener = loop {
                        if *cancel_rx.borrow() {
                            info!("[orchestrator] binding cancelled before next attempt");
                            return;
                        }

                        let attempt = status
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .attempt
                            .unwrap_or(0)
                            .saturating_add(1);
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.begin_attempt(attempt);
                        });

                        match bind_fixed_port(&bind_host, listen_port) {
                            Ok(listener) => break listener,
                            Err(message) => {
                                error!(
                                    "[orchestrator] bind attempt {}/{} failed: {}",
                                    attempt, ORCHESTRATOR_BIND_MAX_ATTEMPTS, message
                                );
                                update_orchestrator_status(
                                    &status,
                                    ui_for_status.as_ref(),
                                    |current| {
                                        current.record_bind_failure(
                                            attempt,
                                            message,
                                            unix_time_millis(),
                                        );
                                    },
                                );
                                if attempt >= ORCHESTRATOR_BIND_MAX_ATTEMPTS {
                                    return;
                                }
                                let delay = std::time::Duration::from_millis(
                                    ORCHESTRATOR_BIND_RETRY_DELAYS_MS[(attempt - 1) as usize],
                                );
                                if !wait_for_bind_retry(cancel_rx.clone(), delay).await {
                                    info!("[orchestrator] binding retry cancelled");
                                    return;
                                }
                            }
                        }
                    };

                    let addr = match listener.local_addr() {
                        Ok(addr) => addr,
                        Err(error) => {
                            let message = format!("Orchestrator 无法读取监听地址：{error}");
                            error!("[orchestrator] {message}");
                            update_orchestrator_status(
                                &status,
                                ui_for_status.as_ref(),
                                |current| current.mark_failed(message),
                            );
                            return;
                        }
                    };
                    let port = addr.port();
                    info!(
                        "[orchestrator] HTTP + MCP server listening on {}:{}",
                        bind_host, port
                    );

                    let config = serde_json::json!({
                        "service": "cc-panes-orchestrator",
                        "pid": std::process::id(),
                        "startedAt": started_at,
                        "mcpServers": {
                            "ccpanes": {
                                "type": "http",
                                "url": format!("http://127.0.0.1:{}/mcp?token={}", port, token),
                                "headers": {
                                    "Authorization": format!("Bearer {}", token)
                                }
                            }
                        },
                        // cc-panes-web 代理专用（不注入会话）：只有它能声明请求来源。
                        "bridge": { "token": bridge_token }
                    });
                    let config_path = app_paths_for_config
                        .data_dir()
                        .join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
                    if !host_coordinator::term_still_ours(host_term.as_ref(), "publication").await {
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.mark_failed(
                                "编排租约已被其他宿主接管，未发布 endpoint".to_string(),
                            )
                        });
                        return;
                    }
                    match cc_panes_core::utils::orchestrator_manifest_lifecycle::publish(
                        app_paths_for_config.data_dir(),
                        config,
                    ) {
                        Ok(_) => info!(
                            "[orchestrator] MCP config written to {}",
                            config_path.display()
                        ),
                        Err(error) => {
                            error!("[orchestrator] Failed to write MCP config: {}", error);
                            update_orchestrator_status(
                                &status,
                                ui_for_status.as_ref(),
                                |current| {
                                    current.mark_failed(format!(
                                        "Orchestrator endpoint publication failed: {error}"
                                    ))
                                },
                            );
                            return;
                        }
                    }

                    // Do not advertise a cached endpoint until its manifest is durable.
                    state
                        .local_terminal_service
                        .set_orchestrator_info(port, token.clone());

                    update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                        current.mark_ready(port);
                    });

                    let level_scan_state = CollabCtx::from_app_state(&state);
                    let directive_runtime = CollabCtx::from_app_state(&state);
                    let directive_transitions = state.session_state_machine.subscribe_transitions();
                    let heavy_jobs =
                        heavy_job_gate_or_passthrough(&desktop_late.heavy_job_gate, &state.token);
                    crate::services::heavy_job_routes::spawn_reaper(&heavy_jobs);
                    // 租约并发申请，不推迟 serve；只有驱动器等第一次申请结束
                    // （docs/123 S1：行为中性，拿不到也照常起驱动器；等待中 cancel 就不起）。
                    // auto 任期不走 S1 的租约任务（它只记日志、失去后会重新申请），改由
                    // 只续本 fence 的任期心跳守住（host_coordinator）。
                    let host_lease = if host_term.is_none() {
                        lease::start_desktop_lease(
                            state.late_services.orchestration_lease.get(),
                            lease::desktop_lease_owner(started_at),
                            state
                                .settings_service
                                .get_settings()
                                .orchestrator
                                .lease_enforce,
                            cancel_rx.clone(),
                        )
                    } else {
                        None
                    };
                    let term_heartbeat = host_coordinator::spawn_term_heartbeat(host_term.as_ref());
                    let term_lost = term_heartbeat
                        .as_ref()
                        .map(cc_panes_core::services::TermHeartbeat::lost);
                    if !host_coordinator::term_still_ours(host_term.as_ref(), "the workflow driver")
                        .await
                    {
                        host_coordinator::end_term(term_heartbeat).await;
                        if let Err(error) =
                            cc_panes_core::utils::orchestrator_manifest_lifecycle::retire(
                                app_paths_for_config.data_dir(),
                                std::process::id(),
                                started_at,
                            )
                        {
                            warn!("[orchestrator] Could not retire owned endpoint: {error}");
                        }
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current
                                .mark_failed("编排租约已被其他宿主接管，编排服务已停止".to_string())
                        });
                        return;
                    }
                    let driver_gate = Arc::new({
                        let state = state.clone();
                        let driver_cancel = cancel_rx.clone();
                        // auto 任期没有 S1 租约任务：S4 的 fencing 用任期自己的租约服务（它缓存的
                        // 就是任期 fence），enforce 同样取 `orchestrator.lease_enforce`。
                        let workflow_lease = host_lease
                            .as_ref()
                            .map(lease::DesktopLeaseRun::workflow_lease)
                            .or_else(|| {
                                host_coordinator::term_workflow_lease(
                                    host_term.as_ref(),
                                    state
                                        .settings_service
                                        .get_settings()
                                        .orchestrator
                                        .lease_enforce,
                                )
                            });
                        lease::spawn_gated_driver(
                            host_lease
                                .as_ref()
                                .map(lease::DesktopLeaseRun::first_attempt),
                            cancel_rx.clone(),
                            lease::FIRST_ATTEMPT_WAIT,
                            move || {
                                workflow_tools::spawn_workflow_driver(
                                    state,
                                    driver_cancel,
                                    workflow_lease,
                                )
                            },
                        )
                    });
                    let supervision = worker_supervision::install(
                        CollabCtx::from_app_state(&state),
                        state.launch_history_service.clone(),
                    );
                    // 四个桥子路由的 State 要 `AppHandle`：在组合根里构造，凭证与原来一样取自
                    // AppState 的两枚令牌（同一份 Arc，轮换可见）。
                    let bridge_creds = bridge_credentials(&state);
                    let bridge = desktop_bridge_routes(app_handle, bridge_creds, heavy_jobs);
                    let app = build_router(state, bridge);

                    tokio::spawn(run_pending_report_level_scan(level_scan_state));
                    tokio::spawn(run_pending_directive_level_scan(directive_runtime.clone()));
                    tokio::spawn(run_pending_directive_transition_consumer(
                        directive_runtime,
                        directive_transitions,
                    ));

                    // 启动服务器
                    info!("[orchestrator] axum::serve starting...");
                    let stop_signal = {
                        let driver_gate = driver_gate.clone();
                        host_coordinator::shutdown_or_lost(
                            wait_for_orchestrator_shutdown(cancel_rx.clone()),
                            term_lost.clone(),
                            move || driver_gate.close(),
                        )
                    };
                    // auto 任期失去租约：不等连接排空，立即退役 manifest、置失败、停监督任务。
                    let supervision_aborts: Vec<_> =
                        supervision.iter().map(|task| task.abort_handle()).collect();
                    let on_lost = {
                        let driver_gate = driver_gate.clone();
                        let status = status.clone();
                        let ui = ui_for_status.clone();
                        let data_dir = app_paths_for_config.data_dir().to_path_buf();
                        move || {
                            driver_gate.close();
                            for task in &supervision_aborts {
                                task.abort();
                            }
                            if let Err(error) =
                                cc_panes_core::utils::orchestrator_manifest_lifecycle::retire(
                                    &data_dir,
                                    std::process::id(),
                                    started_at,
                                )
                            {
                                warn!("[orchestrator] Could not retire owned endpoint: {error}");
                            }
                            update_orchestrator_status(&status, ui.as_ref(), |current| {
                                current.mark_failed(
                                    "编排租约已被其他宿主接管，编排服务已停止".to_string(),
                                )
                            });
                        }
                    };
                    let serve_result = host_coordinator::serve_term(
                        std::future::IntoFuture::into_future(
                            // 来源地址（`ConnectInfo`）供 `mcp_auth_middleware` 判定远程调用方。
                            axum::serve(
                                listener,
                                app.into_make_service_with_connect_info::<SocketAddr>(),
                            )
                            .with_graceful_shutdown(stop_signal),
                        ),
                        term_lost.clone(),
                        on_lost,
                        host_coordinator::LOST_TERM_DRAIN,
                    )
                    .await;
                    driver_gate.close();
                    for task in supervision {
                        task.abort();
                    }
                    // 租约任务在 runtime 结束前必定 join（cancel 时它已先行释放）。
                    if let Some(host_lease) = host_lease {
                        host_lease.finish().await;
                    }
                    let lease_lost = term_lost.as_ref().is_some_and(|lost| *lost.borrow());
                    host_coordinator::end_term(term_heartbeat).await;
                    let cancelled = *cancel_rx.borrow();
                    if let Err(error) =
                        cc_panes_core::utils::orchestrator_manifest_lifecycle::retire(
                            app_paths_for_config.data_dir(),
                            std::process::id(),
                            started_at,
                        )
                    {
                        warn!("[orchestrator] Could not retire owned endpoint: {error}");
                    }
                    if let Err(ref error) = serve_result {
                        error!("[orchestrator] Server error: {}", error);
                    }
                    if cancelled {
                        info!("[orchestrator] server stopped after application shutdown");
                    } else if lease_lost {
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current
                                .mark_failed("编排租约已被其他宿主接管，编排服务已停止".to_string())
                        });
                    } else {
                        let message = serve_result
                            .as_ref()
                            .err()
                            .map(|error| format!("Orchestrator server 已停止：{error}"))
                            .unwrap_or_else(|| "Orchestrator server 意外停止".to_string());
                        warn!("[orchestrator] {message}");
                        update_orchestrator_status(&status, ui_for_status.as_ref(), |current| {
                            current.mark_failed(message)
                        });
                    }
                });
                warn!("[orchestrator] rt.block_on returned — runtime thread exiting");
            });

        if let Err(error) = spawn_result {
            let message = format!("Orchestrator 启动线程创建失败：{error}");
            update_orchestrator_status(
                &status_for_spawn_error,
                ui_for_spawn_error.as_ref(),
                |current| current.mark_failed(message.clone()),
            );
            return Err(anyhow::anyhow!(message));
        }

        Ok(())
    }
}

impl OrchestratorService {
    /// `TauriUi` 与 `TauriNotifier`：构造时不订阅、不 spawn。
    fn tauri_ui_ports(
        &self,
        inputs: &OrchestratorStateInputs,
    ) -> (
        Arc<dyn ports::OrchestratorUi>,
        Arc<dyn ports::OrchestratorNotifier>,
    ) {
        let ui: Arc<dyn ports::OrchestratorUi> = Arc::new(ports::TauriUi::new(
            inputs.app_handle.clone(),
            self.pending_queries.clone(),
            inputs.ccchan_service.clone(),
        ));
        let notifier: Arc<dyn ports::OrchestratorNotifier> = Arc::new(ports::TauriNotifier::new(
            inputs.app_handle.clone(),
            inputs.notification_service.clone(),
            inputs.settings_service.clone(),
        ));
        (ui, notifier)
    }

    /// 由输入与 `OrchestratorService` 上共享的表拼出 `AppState`。**只构造**：不绑端口、不发
    /// manifest、不装状态机 listener、不起驱动器 / 监督 / 扫描（那些都在 `start()` 里）。
    fn assemble_state(
        &self,
        inputs: &OrchestratorStateInputs,
        ui: Arc<dyn ports::OrchestratorUi>,
        notifier: Arc<dyn ports::OrchestratorNotifier>,
        desktop_late: &ports::DesktopLateServices,
    ) -> AppState {
        let app_handle = &inputs.app_handle;
        // 登记簿按工作空间分目录（docs/98），每个工作空间一个共享实例（一把锁）。lib.rs 已
        // manage 了 hub 供 resume_binding_service 写回 resumeChatId；这里取同一份，拿不到才自建。
        let late_services = ports::LateServices::from_tauri(app_handle);
        let cursor_bridge_hub = late_services
            .cursor_bridge_hub
            .get()
            .unwrap_or_else(|| Arc::new(CursorBridgeHub::new(inputs.app_paths.clone())));
        AppState {
            retry_gate: self.retry_gate.clone(),
            token: self.token.clone(),
            bridge_token: self.bridge_token.clone(),
            guest_tokens: self.guest_tokens.clone(),
            // 只有 `start()` 按绑定决策收紧；UI 提供者状态不监听端口。
            remote_peers: Default::default(),
            started_at: self.started_at,
            local_terminal_service: inputs.local_terminal_service.clone(),
            terminal_backend: Arc::new(DesktopSessionBackend::new(
                inputs.terminal_backend.clone(),
                Arc::new(TauriSessionCreator::new(app_handle.clone())),
            )),
            session_restore_service: inputs.session_restore_service.clone(),
            provider_service: inputs.provider_service.clone(),
            launch_profile_service: inputs.launch_profile_service.clone(),
            shared_mcp_service: inputs.shared_mcp_service.clone(),
            mcp_config_service: inputs.mcp_config_service.clone(),
            project_service: inputs.project_service.clone(),
            workspace_service: inputs.workspace_service.clone(),
            ssh_machine_service: inputs.ssh_machine_service.clone(),
            todo_service: inputs.todo_service.clone(),
            memory_service: inputs.memory_service.clone(),
            task_binding_service: inputs.task_binding_service.clone(),
            task_queue_service: inputs.task_queue_service.clone(),
            spec_service: inputs.spec_service.clone(),
            skill_service: inputs.skill_service.clone(),
            external_skill_registry: inputs.external_skill_registry.clone(),
            launch_history_service: inputs.launch_history_service.clone(),
            history_watch_manager: inputs.history_watch_manager.clone(),
            settings_service: inputs.settings_service.clone(),
            plan_archive_service: inputs.plan_archive_service.clone(),
            runner_service: inputs.runner_service.clone(),
            dsh_service: inputs.dsh_service.clone(),
            start_locks: inputs.start_locks.clone(),
            session_state_machine: self.session_state_machine.clone(),
            ui,
            notifier,
            late_services,
            host_surface: host_surface::HostSurface::desktop(),
            ui_tools: Arc::new(LocalDesktopTools),
            host: cc_panes_orchestrator::host_ports::HostExtensions::new()
                .with(desktop_late.clone()),
            browser_control: Arc::new(TauriBrowserControl::new(app_handle.clone())),
            app_paths: inputs.app_paths.clone(),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            last_request_times: Arc::new(RestRateLimiter::new()),
            pending_queries: self.pending_queries.clone(),
            pending_worker_reports: self.pending_worker_reports.clone(),
            report_delivery_locks: self.report_delivery_locks.clone(),
            sent_report_keys: self.sent_report_keys.clone(),
            failed_report_events: self.failed_report_events.clone(),
            pending_directives: self.pending_directives.clone(),
            directive_delivery_locks: self.directive_delivery_locks.clone(),
            pipe_event_service: Arc::new(PipeEventService::new(Arc::new(
                crate::emitter::TauriEmitter::new(app_handle.clone()),
            ))),
            cursor_bridge_hub,
            ai_panels: self.ai_panels.clone(),
            ai_panel_repo: inputs.ai_panel_repo.clone(),
            mcp_tool_call_stats_repo: inputs.mcp_tool_call_stats_repo.clone(),
        }
    }

    /// daemon 当宿主时桌面的「UI 提供者 `AppState`」（docs/123 §8.4.4 D1，S8b-3a）：只用来
    /// 执行 daemon 经 control WS 转发来的「桌面执行」工具（[`super::forwarded_tools`]）。
    /// 服务与 `start()` 相同；`pending_queries` / `ai_panels` 等与 `OrchestratorService`
    /// 共用同一个 `Arc`，所以 `respond_orchestrator_query` / `record_ai_panel_event` 照常落到
    /// 它身上。**不绑端口、不发 manifest，也不装 listener、驱动器、监督和扫描。**
    pub fn ui_provider_state(&self, inputs: &OrchestratorStateInputs) -> AppState {
        let (ui, notifier) = self.tauri_ui_ports(inputs);
        let desktop_late = ports::DesktopLateServices::from_tauri(&inputs.app_handle);
        self.assemble_state(inputs, ui, notifier, &desktop_late)
    }
}

/// W8 门禁状态由 lib.rs manage（带设置 / 台账 / 事件）；拿不到就挂一个
/// 永远透传的替身，路由存在但不生效，ctl 侧表现为"门禁关"。
pub(super) fn heavy_job_gate_or_passthrough(
    heavy_job_gate: &ports::Late<crate::services::HeavyJobGateState>,
    token: &crate::services::OrchestratorToken,
) -> Arc<crate::services::HeavyJobGateState> {
    heavy_job_gate.get().unwrap_or_else(|| {
        warn!("[orchestrator] heavy job gate state missing; routes passthrough");
        Arc::new(crate::services::HeavyJobGateState::new(
            token.clone(),
            Arc::new(crate::services::heavy_job_routes::DisabledHeavyJobEnvironment),
        ))
    })
}

/// Both desktop listeners use the managed services and the same route bodies.
pub(super) fn desktop_bridge_routes(
    app_handle: AppHandle,
    bridge_creds: crate::services::bridge_auth::BridgeCredentials,
    heavy_jobs: Arc<crate::services::HeavyJobGateState>,
) -> BridgeSubRouters {
    BridgeSubRouters {
        heavy_jobs: crate::services::heavy_job_routes::desktop_router(
            heavy_jobs,
            app_handle
                .state::<Arc<crate::services::TerminalBackendState>>()
                .inner()
                .clone(),
        ),
        acp: crate::services::acp_bridge_routes::router(
            crate::services::acp_bridge_routes::AcpBridgeState::new(
                bridge_creds.clone(),
                app_handle.clone(),
            ),
        ),
        mesh: crate::services::bot_mesh::routes::router(
            crate::services::bot_mesh::routes::MeshRouteState::new(
                bridge_creds.clone(),
                app_handle.clone(),
            ),
        ),
        automations: crate::services::automation_routes::router(
            bridge_creds.clone(),
            app_handle.clone(),
        ),
        provider_export: crate::services::provider_export_routes::router(
            crate::services::provider_export_routes::ProviderExportRouteState::new(
                bridge_creds,
                app_handle,
            ),
        ),
    }
}
