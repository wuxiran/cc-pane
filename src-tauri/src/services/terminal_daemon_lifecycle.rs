use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cc_panes_core::services::TerminalDaemonClient;
use cc_panes_core::utils::binary_identity::binary_sha256;
use cc_panes_core::utils::{no_window_command, AppPaths, AppResult};
use tracing::{info, warn};

use crate::utils::AppError;

const MANIFEST_FILE: &str = "daemon-manifest.json";
const DAEMON_BIN_ENV: &str = "CCPANES_TERMINAL_DAEMON_BIN";

/// 两次重连尝试之间的最小间隔。
///
/// daemon 起不来时（二进制缺失、端口被占）失败会连续到来，没有节流就会
/// 每次操作都 spawn 一个进程。宁可让用户多等一下，也不要刷出一堆僵尸。
const RECONNECT_THROTTLE: Duration = Duration::from_secs(5);

/// 最近一次检查时，正在用的 daemon 的 macOS 隐私归属是否已与本 app 不同。
/// 只用于设置页提示，不参与任何控制流。
static DAEMON_ATTRIBUTION_DRIFTED: AtomicBool = AtomicBool::new(false);

/// 设置页「权限」提示读：daemon 是上次 app 运行留下的、新会话的隐私授权不记在 CC-Panes 名下。
pub fn daemon_attribution_drifted() -> bool {
    DAEMON_ATTRIBUTION_DRIFTED.load(Ordering::Relaxed)
}

pub struct TerminalDaemonLifecycle;

impl TerminalDaemonLifecycle {
    pub fn enabled_from_env() -> bool {
        std::env::var("CCPANES_TERMINAL_DAEMON")
            .ok()
            .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
    }

    /// 按桌面启动时的设置快照决定拉起 daemon 时带不带编排宿主参数（route B S8a）。
    /// 只第一次调用生效；只在 `auto` 时读端口环境变量。
    pub fn snapshot_orchestrator_host_args(
        settings: &cc_panes_core::models::orchestrator_settings::OrchestratorSettings,
    ) {
        let args = if settings.desktop_is_host() {
            Vec::new()
        } else {
            let host_env =
                std::env::var(cc_panes_core::models::orchestrator_settings::ORCHESTRATOR_HOST_ENV)
                    .ok();
            let port_env =
                std::env::var(cc_panes_core::utils::orchestrator_manifest::ORCHESTRATOR_PORT_ENV)
                    .ok();
            orchestrator_host_args_for(settings, host_env.as_deref(), port_env.as_deref())
        };
        let _ = ORCHESTRATOR_HOST_ARGS.set(args);
    }

    pub(crate) fn start_at_login(
        paths: &AppPaths,
        resources: Option<&Path>,
        config: &Path,
    ) -> AppResult<()> {
        let lock = startup_lock(paths)?;
        let manifest = paths.runtime_dir().join(MANIFEST_FILE);
        if try_connect_manifest(&manifest).is_some() {
            return Ok(());
        }
        let binary = installed_daemon_binary(resources)?;
        let mut child = start_daemon_process(&binary, paths, config)?;
        let client = wait_for_manifest(&manifest, Duration::from_secs(10))?;
        if client.status()?.pid != child.id() {
            return Err(AppError::from(
                "Another daemon published a different manifest during login",
            ));
        }
        drop(lock);
        // Keep Linux autostart cgroups and AppImage mounts alive. The launch
        // agent on macOS also stays responsible for its own process tree.
        child.wait()?;
        Ok(())
    }

    pub fn connect_or_start(
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        config_path: &Path,
    ) -> AppResult<TerminalDaemonClient> {
        let _startup = startup_lock(app_paths)?;
        let manifest_path = app_paths.runtime_dir().join(MANIFEST_FILE);
        let daemon_binary = resolve_daemon_binary(resource_dir);

        if let Some(client) = try_connect_manifest(&manifest_path) {
            match daemon_binary.as_ref() {
                Ok(binary) => match upgrade_if_idle_and_unshared(
                    binary,
                    app_paths,
                    config_path,
                    &manifest_path,
                    &client,
                    false,
                ) {
                    Ok(Some(replacement)) => return Ok(replacement),
                    Ok(None) => return Ok(client),
                    Err(error) => {
                        warn!(error = %error, "terminal daemon upgrade attempt failed; keeping current client");
                        return Ok(client);
                    }
                },
                Err(_) => return Ok(client),
            }
        }

        let daemon_binary = daemon_binary?;
        start_daemon_process(&daemon_binary, app_paths, config_path)?;
        wait_for_manifest(&manifest_path, Duration::from_secs(5))
    }

    /// daemon 掉线后的重连。
    ///
    /// `connect_or_start` 此前只在 `[boot]` 期调用一次：daemon 中途死掉后，
    /// app 手里的 client 一直指着死地址，之后每次开终端都 `connection timed out`，
    /// **不重启整个应用就永远好不了**。daemon 被定位成「跨 app 重启存活的锚点」，
    /// 却没有反向的韧性——这是基础设施只建了一半。
    ///
    /// 与 `connect_or_start` 的差别只有节流：失败路径会被高频触发。
    pub fn reconnect_throttled(
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        config_path: &Path,
    ) -> AppResult<TerminalDaemonClient> {
        static LAST_ATTEMPT: std::sync::OnceLock<std::sync::Mutex<Option<Instant>>> =
            std::sync::OnceLock::new();
        let cell = LAST_ATTEMPT.get_or_init(|| std::sync::Mutex::new(None));
        {
            let mut guard = cell.lock().unwrap_or_else(|error| error.into_inner());
            let now = Instant::now();
            if !should_attempt_reconnect(*guard, now) {
                return Err(AppError::from(
                    "terminal daemon reconnect throttled; retry shortly",
                ));
            }
            *guard = Some(now);
        }
        warn!("terminal daemon appears down; attempting reconnect");
        Self::connect_or_start(app_paths, resource_dir, config_path)
    }

    /// Re-evaluate a pending daemon upgrade immediately before a later PTY creation.
    /// This closes the gap where boot deferred for live sessions and no reconnect ever occurred
    /// after the final session exited.
    pub fn recheck_upgrade_before_create(
        app_paths: &AppPaths,
        resource_dir: Option<&Path>,
        config_path: &Path,
        client: &TerminalDaemonClient,
        current_desktop_connected: bool,
    ) -> AppResult<Option<TerminalDaemonClient>> {
        let daemon_binary = resolve_daemon_binary(resource_dir)?;
        let manifest_path = app_paths.runtime_dir().join(MANIFEST_FILE);
        upgrade_if_idle_and_unshared(
            &daemon_binary,
            app_paths,
            config_path,
            &manifest_path,
            client,
            current_desktop_connected,
        )
    }
}

/// 距上次尝试是否已超过节流窗口。抽成纯函数便于直接断言边界，
/// 不必为了测节流去构造 AppPaths / 真实 daemon。
fn should_attempt_reconnect(last_attempt: Option<Instant>, now: Instant) -> bool {
    match last_attempt {
        None => true,
        Some(previous) => now.duration_since(previous) >= RECONNECT_THROTTLE,
    }
}

/// Compare installed bytes with the identity captured by the running daemon.
/// File mtime cannot be compared to process startup time: an old daemon may
/// start after a newer installer was built. Legacy daemons without an identity
/// are replaced once it is safe, then subsequent checks compare exact hashes.
fn pending_daemon_upgrade(
    daemon_binary: &Path,
    client: &TerminalDaemonClient,
    current_desktop_connected: bool,
) -> Option<(String, bool)> {
    // Keep even the legacy status check after the potentially slow binary hash.
    let installed_sha256 = binary_sha256(daemon_binary).ok()?;
    let status = client.status().ok()?;
    let guarded = status
        .capabilities
        .iter()
        .any(|cap| cap == TerminalDaemonClient::IDLE_SHUTDOWN_CAPABILITY);
    let attribution_drifted =
        cc_panes_core::utils::macos_privacy::responsibility_differs_from_self(status.pid);
    DAEMON_ATTRIBUTION_DRIFTED.store(attribution_drifted, Ordering::Relaxed);
    let missing_host = needs_host_restart(
        !orchestrator_host_args().is_empty(),
        status.orchestrator.as_ref(),
        std::env::var("CC_PANES_DAEMON_ORCHESTRATOR")
            .ok()
            .as_deref(),
        cfg!(target_os = "linux")
            && std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|release| {
                let release = release.to_ascii_lowercase();
                release.contains("microsoft") || release.contains("wsl")
            }),
    );
    decide_daemon_upgrade(
        &installed_sha256,
        status.binary_sha256.as_deref(),
        attribution_drifted,
        missing_host,
        status.session_count,
        status.desktop_client_count,
        current_desktop_connected,
    )
    .map(|reason| (reason, guarded))
}

// An idle daemon launched in desktop mode has the same binary identity but
// lacks the host supervisor. Never restart for an unknown or ineligible mode.
fn needs_host_restart(
    requested: bool,
    status: Option<&cc_panes_core::services::DaemonOrchestratorStatus>,
    switch: Option<&str>,
    under_wsl: bool,
) -> bool {
    requested
        && !under_wsl
        && !switch.is_some_and(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "no"
            )
        })
        && status.is_some_and(|s| !s.enabled && s.reason.as_deref() == Some("notRequested"))
}

/// 换代判定的纯函数部分，抽出来便于直接断言边界（构造真 daemon 太贵）。
///
/// `attribution_drifted`（仅 macOS）：daemon 的 TCC responsible process 已不是本 app 的
/// （它是上一次 app 运行时拉起的，那个 app 已退出）。此时它新拉起的会话会被系统当成
/// 「CLI 自己负责自己」，隐私弹窗落在 node / claude 名下、给 CC-Panes 的授权无效。
/// 与换代同一套守卫：有活会话或其他桌面实例时宁可保住会话，只记日志。
fn decide_daemon_upgrade(
    installed_sha256: &str,
    running_sha256: Option<&str>,
    attribution_drifted: bool,
    missing_host: bool,
    session_count: usize,
    desktop_client_count: Option<usize>,
    current_desktop_connected: bool,
) -> Option<String> {
    let identity_differs = Some(installed_sha256) != running_sha256;
    if !identity_differs && !attribution_drifted && !missing_host {
        return None;
    }
    if attribution_drifted && session_count > 0 {
        warn!(
            session_count,
            "terminal daemon was started by a previous app run; new sessions will not be \
             attributed to CC-Panes by macOS privacy (TCC) until the daemon is replaced \
             (happens automatically once all sessions are closed)"
        );
    }
    if session_count > 0 {
        // 不是错误：这是我们**选择**保住会话。等用户把会话关完，下次启动自然换代。
        info!(
            session_count,
            "terminal daemon replacement pending (binary, host mode or privacy attribution), but sessions are live; deferring"
        );
        return None;
    }
    if let Some(desktop_client_count) = desktop_client_count {
        let current_client_count = if current_desktop_connected { 1 } else { 0 };
        if desktop_client_count > current_client_count {
            info!(
                desktop_client_count,
                current_desktop_connected,
                "terminal daemon replacement pending, but another desktop instance is connected; deferring"
            );
            return None;
        }
    } else {
        // 旧 daemon 没有该字段：兼容降级到 v0.11.7 的 session-only 判据。
        // 新 daemon 还会根据本实例控制 WS 是否已连上，排除当前实例后要求没有其他客户端。
        warn!("terminal daemon status has no desktopClientCount; using legacy session-only upgrade guard");
    }
    let reason = if identity_differs {
        "installed terminal daemon identity differs"
    } else if missing_host {
        "desktop now requests an orchestration host"
    } else {
        "terminal daemon privacy attribution (TCC responsible process) drifted from this app"
    };
    Some(format!(
        "{reason}; no sessions or other desktop clients are using it"
    ))
}

fn upgrade_if_idle_and_unshared(
    daemon_binary: &Path,
    app_paths: &AppPaths,
    config_path: &Path,
    manifest_path: &Path,
    client: &TerminalDaemonClient,
    current_desktop_connected: bool,
) -> AppResult<Option<TerminalDaemonClient>> {
    let Some((reason, guarded)) =
        pending_daemon_upgrade(daemon_binary, client, current_desktop_connected)
    else {
        return Ok(None);
    };
    if guarded {
        if !client.shutdown_if_idle()? {
            info!("terminal daemon became busy during upgrade; deferring replacement");
            return Ok(None);
        }
    } else {
        // Only pre-capability daemons use the old best-effort shutdown. A busy
        // response, 404 or transport error above must never reach this path.
        client.shutdown()?;
    }
    info!(reason = %reason, "terminal daemon accepted shutdown for replacement");
    if !wait_for_daemon_exit(client, Duration::from_secs(5)) {
        return Err(AppError::from(
            "old terminal daemon did not exit within timeout; replacement was not started",
        ));
    }
    start_daemon_process(daemon_binary, app_paths, config_path)?;
    wait_for_manifest(manifest_path, Duration::from_secs(5)).map(Some)
}

/// 等旧 daemon 真的退出（health 探不通即为退出）。daemon 使用随机端口，端口冲突
/// 不会替我们阻止双实例；超时必须明确拒绝启动 replacement，避免两个 daemon 争写 manifest。
fn wait_for_daemon_exit(client: &TerminalDaemonClient, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if client.health().is_err() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    warn!("old terminal daemon did not exit within timeout");
    false
}

fn try_connect_manifest(manifest_path: &Path) -> Option<TerminalDaemonClient> {
    let client = TerminalDaemonClient::from_manifest_path(manifest_path).ok()?;
    if let Err(error) = client.health() {
        warn!(
            manifest = %manifest_path.display(),
            error = %error,
            "terminal daemon manifest health probe failed"
        );
        return None;
    }
    if let Err(error) = client.status() {
        warn!(
            manifest = %manifest_path.display(),
            error = %error,
            "terminal daemon manifest status probe failed"
        );
        return None;
    }
    info!(manifest = %manifest_path.display(), "reusing terminal daemon");
    Some(client)
}

/// 合并两份 PATH（primary 优先、保序去重）。纯函数，供测试。
#[cfg_attr(target_os = "windows", allow(dead_code))] // 生产调用方在 not(windows) 注入块里
fn merge_path_entries(primary: &str, secondary: &str) -> String {
    let mut entries: Vec<&str> = Vec::new();
    for entry in primary.split(':').chain(secondary.split(':')) {
        if entry.is_empty() {
            continue;
        }
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries.join(":")
}

/// 由本 app 直接 spawn（不经 launchd、不 disclaim），daemon 及其拉起的会话的
/// TCC responsible process 都是本 app——隐私授权记在 CC-Panes 名下。别改成
/// `launchctl submit` / `open` / 带 disclaim 的 posix_spawn，否则会话弹窗会改记到
/// daemon 或 CLI 二进制名下。
fn start_daemon_process(
    daemon_binary: &Path,
    app_paths: &AppPaths,
    config_path: &Path,
) -> AppResult<std::process::Child> {
    std::fs::create_dir_all(app_paths.runtime_dir())?;
    DAEMON_ATTRIBUTION_DRIFTED.store(false, Ordering::Relaxed);

    let mut command = no_window_command(daemon_binary);
    command
        .arg("--runtime-dir")
        .arg(app_paths.runtime_dir())
        .arg("--cwd")
        .arg(app_paths.data_dir())
        .arg("--data-dir")
        .arg(app_paths.data_dir())
        // app 的 config.toml 在 config dir（~/.cc-panes[-dev]/），自定义 data_dir 时
        // 与 data_dir/config.toml 不是同一份；显式传给 daemon 保证设置热重读一致。
        .arg("--config-path")
        .arg(config_path)
        // route B S8a：只有 `orchestrator.host = auto` 才带宿主参数；默认 `desktop` 不加任何参数。
        .args(orchestrator_host_args())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    // daemon 自身没有 PATH 修正逻辑，只能继承 spawn 时刻的环境。若 daemon 在
    // 首启后台 shell 刷新完成之前被拉起，会永久带着残缺 fallback PATH——这里
    // 把缓存 PATH（login shell 抓取的完整版）与当前进程 PATH 合并后显式注入。
    #[cfg(not(target_os = "windows"))]
    {
        let cached = std::fs::read_to_string(crate::get_path_cache_file())
            .ok()
            .and_then(|raw| crate::sanitize_path_output(&raw));
        if let Some(cached) = cached {
            let current = std::env::var("PATH").unwrap_or_default();
            command.env("PATH", merge_path_entries(&cached, &current));
        }
    }

    let child = command.spawn().map_err(|error| {
        AppError::from(format!(
            "failed to start terminal daemon {}: {}",
            daemon_binary.display(),
            error
        ))
    })?;

    info!(binary = %daemon_binary.display(), "terminal daemon start requested");
    Ok(child)
}

/// 启动时由桌面按自己的设置快照写一次（`lib.rs`，连 daemon 之前）；之后每次拉起 daemon
/// 都用它，**不再读配置文件**。没写过（或默认 `desktop`）= 空。
static ORCHESTRATOR_HOST_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// daemon 的编排宿主参数（docs/123 §3.2）。默认 `desktop` 为空：daemon 命令行与之前逐字节相同。
fn orchestrator_host_args() -> Vec<String> {
    ORCHESTRATOR_HOST_ARGS.get().cloned().unwrap_or_default()
}

fn orchestrator_host_args_for(
    settings: &cc_panes_core::models::orchestrator_settings::OrchestratorSettings,
    host_env: Option<&str>,
    port_env: Option<&str>,
) -> Vec<String> {
    if settings.host_mode_with_env(host_env)
        == cc_panes_core::models::orchestrator_settings::OrchestratorHostMode::Desktop
    {
        return Vec::new();
    }
    // 与桌面 `decide_port` 同一套规则：逃生阀非法时退回固定端口。
    let port = cc_panes_core::utils::orchestrator_manifest::resolve_orchestrator_port(port_env)
        .unwrap_or(cc_panes_core::utils::orchestrator_manifest::ORCHESTRATOR_FIXED_PORT);
    vec![
        "--orchestrator-host".to_string(),
        "--orchestrator-port".to_string(),
        port.to_string(),
        "--orchestrator-bind-mode".to_string(),
        settings.bind_mode.clone(),
    ]
}

fn wait_for_manifest(manifest_path: &Path, timeout: Duration) -> AppResult<TerminalDaemonClient> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(client) = try_connect_manifest(manifest_path) {
            return Ok(client);
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    Err(AppError::from(format!(
        "terminal daemon did not publish manifest within {}ms: {}",
        timeout.as_millis(),
        manifest_path.display()
    )))
}

fn startup_lock(paths: &AppPaths) -> AppResult<std::fs::File> {
    std::fs::create_dir_all(paths.runtime_dir())?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(paths.runtime_dir().join("daemon-start.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn installed_daemon_binary(resources: Option<&Path>) -> AppResult<PathBuf> {
    let name = daemon_binary_name();
    if let Some(binary) = resources
        .map(|base| base.join("binaries").join(name))
        .filter(|p| p.is_file())
    {
        return Ok(binary);
    }
    let peer = std::env::current_exe()?.with_file_name(name);
    if peer.is_file() {
        return Ok(peer);
    }
    Err(AppError::from(
        "No installed CC-Panes daemon for login startup",
    ))
}

fn resolve_daemon_binary(resource_dir: Option<&Path>) -> AppResult<PathBuf> {
    let binary_name = daemon_binary_name();

    if let Ok(explicit) = std::env::var(DAEMON_BIN_ENV) {
        let path = PathBuf::from(explicit);
        if path.exists() {
            return Ok(path);
        }
    }

    if let Some(resource_dir) = resource_dir {
        let candidate = resource_dir.join("binaries").join(binary_name);
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            let candidate = exe_dir.join("binaries").join(binary_name);
            if candidate.exists() {
                return Ok(candidate);
            }

            let candidate = exe_dir.join(binary_name);
            if candidate.exists() {
                return Ok(candidate);
            }

            #[cfg(target_os = "macos")]
            if let Some(contents_dir) = exe_dir.parent() {
                let candidate = contents_dir
                    .join("Resources")
                    .join("binaries")
                    .join(binary_name);
                if candidate.exists() {
                    return Ok(candidate);
                }
            }
        }
    }

    for candidate in workspace_daemon_candidates(binary_name) {
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(AppError::from(format!(
        "cc-panes-daemon binary not found; set {DAEMON_BIN_ENV} or run `cargo build -p cc-panes-daemon`"
    )))
}

fn workspace_daemon_candidates(binary_name: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(current_dir) = std::env::current_dir() {
        roots.push(current_dir);
    }
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            roots.push(exe_dir.to_path_buf());
        }
    }

    let mut candidates = Vec::new();
    for root in roots {
        let mut dir = root.as_path();
        for _ in 0..6 {
            candidates.push(dir.join("target").join("debug").join(binary_name));
            candidates.push(dir.join("target").join("release").join(binary_name));
            if let Some(parent) = dir.parent() {
                dir = parent;
            } else {
                break;
            }
        }
    }
    candidates
}

fn daemon_binary_name() -> &'static str {
    if cfg!(windows) {
        "cc-panes-daemon.exe"
    } else {
        "cc-panes-daemon"
    }
}

#[cfg(test)]
#[path = "terminal_daemon_lifecycle_tests.rs"]
mod tests;
