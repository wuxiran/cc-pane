//! 编排服务生命周期：监听绑定决策（loopback / 0.0.0.0、WSL 信号）、固定端口绑定与重试、
//! `OrchestratorStatus` 状态与 `orchestrator-status-changed` 事件。
use super::*;

/// 监听绑定决策（供状态查询与 WSL 安全网提示）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestratorBindDecision {
    /// 实际绑定地址："127.0.0.1" 或 "0.0.0.0"
    pub host: String,
    /// 设置值："auto" | "loopback" | "all"
    pub mode: String,
    /// 决策原因（面向 UI 展示）
    pub reason: String,
    /// WSL 是否为 mirrored 网络（None = 未检测/无 .wslconfig）。
    /// mirrored 下 WSL 内 127.0.0.1 直达 Windows 服务，回环绑定不影响 WSL MCP。
    pub wsl_mirrored: Option<bool>,
}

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
    let mode = settings_service.get_settings().orchestrator.bind_mode;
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

/// 读取 %USERPROFILE%\.wslconfig 判断 WSL2 是否启用 mirrored 网络。
/// None = 文件不存在/不可读（按 NAT 保守处理）。
pub(super) fn wsl_networking_mirrored() -> Option<bool> {
    let home = std::env::var("USERPROFILE").ok()?;
    let content = std::fs::read_to_string(std::path::Path::new(&home).join(".wslconfig")).ok()?;
    Some(parse_wsl_networking_mirrored(&content))
}

pub(super) fn parse_wsl_networking_mirrored(config: &str) -> bool {
    config.lines().any(|line| {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') {
            return false;
        }
        let Some((key, value)) = line.split_once('=') else {
            return false;
        };
        key.trim().eq_ignore_ascii_case("networkingMode")
            && value.trim().eq_ignore_ascii_case("mirrored")
    })
}

/// 纯决策：mode + WSL 使用信号 + WSL 网络模式 → 绑定地址（信号仅 auto 模式提供）
pub(super) fn decide_bind(
    mode: &str,
    wsl_signal: Option<Result<Option<String>, String>>,
    wsl_mirrored: Option<bool>,
) -> OrchestratorBindDecision {
    let mode = mode.to_string();
    match mode.as_str() {
        "loopback" => OrchestratorBindDecision {
            host: "127.0.0.1".to_string(),
            mode,
            reason: "settings: loopback".to_string(),
            wsl_mirrored,
        },
        "all" => OrchestratorBindDecision {
            host: "0.0.0.0".to_string(),
            mode,
            reason: "settings: all interfaces".to_string(),
            wsl_mirrored,
        },
        _ => match wsl_signal.unwrap_or(Ok(None)) {
            Ok(Some(signal)) if wsl_mirrored == Some(true) => OrchestratorBindDecision {
                host: "127.0.0.1".to_string(),
                mode,
                reason: format!(
                    "auto: WSL usage ({signal}) with mirrored networking; loopback reachable from WSL"
                ),
                wsl_mirrored,
            },
            Ok(Some(signal)) => OrchestratorBindDecision {
                host: "0.0.0.0".to_string(),
                mode,
                reason: format!("auto: WSL usage detected ({signal}), NAT/unknown networking"),
                wsl_mirrored,
            },
            Ok(None) => OrchestratorBindDecision {
                host: "127.0.0.1".to_string(),
                mode,
                reason: "auto: no WSL usage detected".to_string(),
                wsl_mirrored,
            },
            Err(error) => {
                warn!(
                    "[orchestrator] WSL usage detection failed ({error}); \
                     falling back to 0.0.0.0 to keep WSL MCP reachable"
                );
                OrchestratorBindDecision {
                    host: "0.0.0.0".to_string(),
                    mode,
                    reason: format!("auto: detection failed ({error}), fail-open"),
                    wsl_mirrored,
                }
            }
        },
    }
}

/// WSL 使用信号：Ok(Some(描述)) 命中，Ok(None) 未命中，Err 读取失败
pub(super) fn wsl_usage_detected(
    workspace_service: &WorkspaceService,
    launch_history_service: &LaunchHistoryService,
) -> Result<Option<String>, String> {
    let workspaces = workspace_service.list_workspaces()?;
    for workspace in &workspaces {
        let cli_default_wsl = workspace
            .cli_environment_defaults
            .as_ref()
            .is_some_and(|defaults| {
                defaults.claude == Some(WorkspaceLaunchEnvironment::Wsl)
                    || defaults.codex == Some(WorkspaceLaunchEnvironment::Wsl)
            });
        if workspace.default_environment == WorkspaceLaunchEnvironment::Wsl
            || workspace.wsl.is_some()
            || cli_default_wsl
            || workspace
                .projects
                .iter()
                .any(|project| project.wsl_remote_path.is_some())
        {
            return Ok(Some(format!("workspace '{}'", workspace.name)));
        }
    }
    let records = launch_history_service.list(500)?;
    if records.iter().any(|record| record.runtime_kind == "wsl") {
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

pub(super) fn unix_time_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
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
mod tests {
    use super::*;

    #[test]
    fn test_generate_token_length() {
        let token = generate_token();
        assert_eq!(token.len(), 32);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }
}

impl OrchestratorService {
    /// 启动 HTTP + MCP 服务器（在 tokio runtime 中运行）
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &self,
        local_terminal_service: Arc<TerminalService>,
        terminal_backend: Arc<TerminalBackendState>,
        session_restore_service: Arc<SessionRestoreService>,
        provider_service: Arc<ProviderService>,
        launch_profile_service: Arc<LaunchProfileService>,
        shared_mcp_service: Arc<SharedMcpService>,
        mcp_config_service: Arc<crate::services::McpConfigService>,
        project_service: Arc<ProjectService>,
        workspace_service: Arc<WorkspaceService>,
        ssh_machine_service: Arc<SshMachineService>,
        todo_service: Arc<TodoService>,
        memory_service: Arc<MemoryService>,
        task_binding_service: Arc<crate::services::TaskBindingService>,
        task_queue_service: Arc<TaskQueueService>,
        spec_service: Arc<SpecService>,
        skill_service: Arc<SkillService>,
        external_skill_registry: Arc<ExternalSkillRegistry>,
        launch_history_service: Arc<LaunchHistoryService>,
        history_watch_manager: Arc<cc_panes_core::services::HistoryWatchManager>,
        notification_service: Arc<NotificationService>,
        ccchan_service: Arc<CCChanService>,
        settings_service: Arc<SettingsService>,
        plan_archive_service: Arc<crate::services::PlanArchiveService>,
        runner_service: Arc<cc_panes_core::services::RunnerService>,
        dsh_service: Arc<cc_panes_core::services::DshService>,
        ai_panel_repo: Arc<cc_panes_core::repository::AiPanelRepository>,
        mcp_tool_call_stats_repo: Arc<cc_panes_core::repository::McpToolCallStatsRepository>,
        turn_notify_registry: Arc<crate::services::TurnNotifyRegistry>,
        start_locks: Arc<StartLocks>,
        app_handle: AppHandle,
        app_paths: Arc<AppPaths>,
    ) -> Result<()> {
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
        let app_paths_for_config = app_paths.clone();

        let bind = resolve_bind_decision(
            &settings_service,
            &workspace_service,
            &launch_history_service,
        );
        info!(
            "[orchestrator] bind decision: host={} mode={} ({})",
            bind.host, bind.mode, bind.reason
        );
        let ui: Arc<dyn ports::OrchestratorUi> = Arc::new(ports::TauriUi::new(
            app_handle.clone(),
            self.pending_queries.clone(),
            ccchan_service,
        ));
        let notifier: Arc<dyn ports::OrchestratorNotifier> = Arc::new(ports::TauriNotifier::new(
            app_handle.clone(),
            notification_service,
            settings_service.clone(),
        ));
        update_orchestrator_status(&self.status, ui.as_ref(), |status| {
            status.bind = Some(bind.clone());
            status.port = None;
            status.lifecycle = OrchestratorLifecycle::Binding;
            status.attempt = None;
            status.last_error = None;
            status.next_retry_at = None;
        });
        let bind_host = bind.host;
        // 登记簿按工作空间分目录（docs/98），每个工作空间一个共享实例（一把锁）。lib.rs 已
        // manage 了 hub 供 resume_binding_service 写回 resumeChatId；这里取同一份，拿不到才自建。
        let late_services = ports::LateServices::from_tauri(&app_handle);
        let desktop_late = ports::DesktopLateServices::from_tauri(&app_handle);
        let cursor_bridge_hub = late_services
            .cursor_bridge_hub
            .get()
            .unwrap_or_else(|| Arc::new(CursorBridgeHub::new(app_paths.clone())));
        let state = AppState {
            retry_gate: self.retry_gate.clone(),
            token: self.token.clone(),
            bridge_token: self.bridge_token.clone(),
            started_at: self.started_at,
            local_terminal_service,
            terminal_backend: Arc::new(DesktopSessionBackend::new(
                terminal_backend,
                Arc::new(TauriSessionCreator::new(app_handle.clone())),
            )),
            session_restore_service,
            provider_service,
            launch_profile_service,
            shared_mcp_service,
            mcp_config_service,
            project_service,
            workspace_service,
            ssh_machine_service,
            todo_service,
            memory_service,
            task_binding_service,
            task_queue_service,
            spec_service,
            skill_service,
            external_skill_registry,
            launch_history_service,
            history_watch_manager,
            settings_service,
            plan_archive_service,
            runner_service,
            dsh_service,
            start_locks,
            session_state_machine: self.session_state_machine.clone(),
            ui,
            notifier,
            late_services,
            host: cc_panes_orchestrator::host_ports::HostExtensions::new()
                .with(desktop_late.clone()),
            browser_control: Arc::new(TauriBrowserControl::new(app_handle.clone())),
            app_paths,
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
            ai_panel_repo,
            mcp_tool_call_stats_repo,
        };

        // 状态机 listener：状态回写 + 通知，然后 worker report 补投（顺序见
        // `install_transition_listeners`）。
        install_transition_listeners(
            &state,
            turn_notify_registry,
            Arc::new(|task| {
                tauri::async_runtime::spawn(task);
            }),
        );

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
                    heavy_jobs.spawn_reaper();
                    // 租约并发申请，不推迟 serve；只有驱动器等第一次申请结束
                    // （docs/123 S1：行为中性，拿不到也照常起驱动器；等待中 cancel 就不起）。
                    let host_lease = lease::start_desktop_lease(
                        state.late_services.orchestration_lease.get(),
                        lease::desktop_lease_owner(started_at),
                        state
                            .settings_service
                            .get_settings()
                            .orchestrator
                            .lease_enforce,
                        cancel_rx.clone(),
                    );
                    let driver_gate = {
                        let state = state.clone();
                        let driver_cancel = cancel_rx.clone();
                        let workflow_lease = host_lease
                            .as_ref()
                            .map(lease::DesktopLeaseRun::workflow_lease);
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
                    };
                    let supervision =
                        worker_supervision::install(CollabCtx::from_app_state(&state));
                    // 四个桥子路由的 State 要 `AppHandle`：在组合根里构造，凭证与原来一样取自
                    // AppState 的两枚令牌（同一份 Arc，轮换可见）。
                    let bridge_creds = bridge_credentials(&state);
                    let bridge = BridgeSubRouters {
                        heavy_jobs: crate::services::heavy_job_routes::router(heavy_jobs),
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
                            crate::services::automation_routes::AutomationRouteState::new(
                                bridge_creds.clone(),
                                app_handle.clone(),
                            ),
                        ),
                        provider_export: crate::services::provider_export_routes::router(
                            crate::services::provider_export_routes::ProviderExportRouteState::new(
                                bridge_creds,
                                app_handle,
                            ),
                        ),
                    };
                    let app = build_router(state, bridge);

                    tokio::spawn(run_pending_report_level_scan(level_scan_state));
                    tokio::spawn(run_pending_directive_level_scan(directive_runtime.clone()));
                    tokio::spawn(run_pending_directive_transition_consumer(
                        directive_runtime,
                        directive_transitions,
                    ));

                    // 启动服务器
                    info!("[orchestrator] axum::serve starting...");
                    let serve_result = axum::serve(listener, app)
                        .with_graceful_shutdown(wait_for_orchestrator_shutdown(cancel_rx.clone()))
                        .await;
                    driver_gate.close();
                    for task in supervision {
                        task.abort();
                    }
                    // 租约任务在 runtime 结束前必定 join（cancel 时它已先行释放）。
                    if let Some(host_lease) = host_lease {
                        host_lease.finish().await;
                    }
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
