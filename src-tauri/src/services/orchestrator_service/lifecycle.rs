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
