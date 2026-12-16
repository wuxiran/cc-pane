mod checkpoint_monitor;
mod control_notifier;
mod identity_routes;
mod keep_awake;
mod logging;
mod orchestrator_control;
mod orchestrator_host;
mod self_check;
mod server;
mod session_output_store;
mod session_reaper;
mod shared_mcp_owner;
mod ui_provider;
mod web_companion;
mod ws_emitter;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cc_cli_adapters::CliToolRegistry;
use cc_panes_core::{
    services::{
        ExternalSkillRegistry, InProcessTerminalBackend, LaunchProfileService,
        ProjectCliHooksService, ProviderSecretStore, ProviderService, SettingsService,
        SharedMcpService, SshCredentialService, TerminalBackend, TerminalService, WorkspaceService,
    },
    utils::{simplify_path, tokio_worker_threads_from_env, AppPaths, APP_DIR_NAME},
};
use clap::Parser;
use tracing::info;

use crate::control_notifier::ControlSessionNotifier;
use crate::server::{generate_token, write_manifest, DaemonConfig};
use crate::session_output_store::SessionOutputStore;
use crate::ws_emitter::WsEmitter;

#[derive(Parser, Debug)]
#[command(name = "cc-panes-daemon", about = "CC-Panes local terminal daemon")]
struct Args {
    /// Host to bind. Defaults to loopback only.
    #[arg(long, default_value = "127.0.0.1")]
    host: IpAddr,

    /// Port to listen on. Use 0 to let the OS choose an available port.
    #[arg(long, default_value_t = 0)]
    port: u16,

    /// Bearer token. A random token is generated when omitted.
    #[arg(long)]
    token: Option<String>,

    /// Directory where daemon-manifest.json is written.
    #[arg(long)]
    runtime_dir: Option<PathBuf>,

    /// Default working directory for local terminal sessions.
    #[arg(long, default_value = ".")]
    cwd: String,

    /// Data directory for cc-panes config/db.
    #[arg(long)]
    data_dir: Option<String>,

    /// Explicit path to config.toml. The app's config lives in its config dir
    /// (~/.cc-panes[-dev]/), which may differ from --data-dir when the user
    /// customizes the data directory; passing it explicitly keeps daemon-side
    /// settings reload (session TTL etc.) reading the same file the app writes.
    #[arg(long)]
    config_path: Option<PathBuf>,

    /// Route B orchestration host flags (docs/123 §3.2, S8).
    #[command(flatten)]
    orchestrator: orchestrator_host::HostArgs,
}

struct DaemonPathResolution {
    default_data_dir: Option<String>,
    config_path: Option<PathBuf>,
    source: &'static str,
}

fn resolve_daemon_paths(explicit_data_dir: Option<&str>) -> DaemonPathResolution {
    if let Some(dir) = non_empty_path(explicit_data_dir) {
        let path = normalize_current_host_path(dir);
        let config_path = path.join("config.toml");
        return DaemonPathResolution {
            default_data_dir: Some(path.to_string_lossy().to_string()),
            config_path: config_path.exists().then_some(config_path),
            source: "cli",
        };
    }

    if let Some(dir) = non_empty_path(std::env::var("CCPANES_DAEMON_DATA_DIR").ok().as_deref()) {
        let path = normalize_current_host_path(dir);
        let config_path = path.join("config.toml");
        return DaemonPathResolution {
            default_data_dir: Some(path.to_string_lossy().to_string()),
            config_path: config_path.exists().then_some(config_path),
            source: "env",
        };
    }

    if let Some(path) = detect_windows_desktop_app_dir() {
        return DaemonPathResolution {
            config_path: Some(path.join("config.toml")),
            default_data_dir: Some(path.to_string_lossy().to_string()),
            source: "windows-desktop",
        };
    }

    DaemonPathResolution {
        default_data_dir: None,
        config_path: None,
        source: "app-default",
    }
}

fn resolve_data_dir(
    explicit_data_dir: Option<&str>,
    settings_data_dir: Option<String>,
    daemon_paths: &DaemonPathResolution,
) -> Option<String> {
    if let Some(dir) = non_empty_path(explicit_data_dir) {
        return Some(
            normalize_current_host_path(dir)
                .to_string_lossy()
                .to_string(),
        );
    }
    if let Some(dir) = non_empty_path(settings_data_dir.as_deref()) {
        return Some(
            normalize_current_host_path(dir)
                .to_string_lossy()
                .to_string(),
        );
    }
    daemon_paths.default_data_dir.clone()
}

fn non_empty_path(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn normalize_current_host_path(path: &str) -> PathBuf {
    normalize_host_path(path, running_under_wsl())
}

/// 只有真的在 WSL 里跑时才把 Windows 路径翻译成 `/mnt/c/...`。
/// daemon 作为 `cc-panes-daemon.exe` 跑在原生 Windows 上时必须保持 `C:\...` 原样，
/// 否则 `AppPaths.data_dir()` 变成 `/mnt/c/...`，后续 `join("wsl-launch")` 用 `\`
/// 拼出混合分隔符路径，wslpath 翻译失败（WSL codex 启动 500）。
fn normalize_host_path(path: &str, under_wsl: bool) -> PathBuf {
    if under_wsl {
        windows_path_to_wsl_path(path).unwrap_or_else(|| PathBuf::from(path))
    } else {
        PathBuf::from(path)
    }
}

fn detect_windows_desktop_app_dir() -> Option<PathBuf> {
    if !running_under_wsl() {
        return None;
    }

    let mut candidates = Vec::new();
    if let Some(profile) = windows_user_profile_from_cmd() {
        if let Some(path) = windows_path_to_wsl_path(&profile) {
            candidates.push(path.join(APP_DIR_NAME));
        }
    }
    if let Ok(user) = std::env::var("USER") {
        candidates.push(PathBuf::from("/mnt/c/Users").join(user).join(APP_DIR_NAME));
    }

    candidates
        .into_iter()
        .find(|path| path.join("workspaces").exists() || path.join("config.toml").exists())
}

fn running_under_wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|release| {
            let release = release.to_ascii_lowercase();
            release.contains("microsoft") || release.contains("wsl")
        })
        .unwrap_or(false)
}

fn windows_user_profile_from_cmd() -> Option<String> {
    let output = std::process::Command::new("cmd.exe")
        .args(["/C", "echo %USERPROFILE%"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let profile = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!profile.is_empty() && !profile.contains('%')).then_some(profile)
}

fn windows_path_to_wsl_path(path: &str) -> Option<PathBuf> {
    let normalized = path.trim().trim_matches('"').replace('\\', "/");
    let bytes = normalized.as_bytes();
    if bytes.len() < 2 || bytes[1] != b':' {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_lowercase();
    if !drive.is_ascii_alphabetic() {
        return None;
    }
    let rest = normalized[2..].trim_start_matches('/');
    Some(PathBuf::from(format!("/mnt/{drive}/{rest}")))
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    let _keychain_ui = cc_panes_core::utils::macos_privacy::suppress_background_keychain_ui()?;
    // 不用 `#[tokio::main]`：默认 worker = 逻辑核数，32 核机器上这个只做 I/O 转发的
    // 进程白起 32 条线程。收口到 2..=8（默认 4，`CC_PANES_TOKIO_WORKERS` 可调）。
    let worker_threads = tokio_worker_threads_from_env();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .enable_all()
        .thread_name("cc-panes-daemon-tokio")
        .build()?;
    runtime.block_on(async_main(worker_threads))
}

// The health thread holds its own Arc. Dropping the local service handle on
// an early return (including a failed manifest write) cannot stop the children.
struct SharedMcpOwnerGuard(Arc<SharedMcpService>);

impl SharedMcpOwnerGuard {
    fn enable(config: &DaemonConfig, service: Arc<SharedMcpService>) -> Result<Self, String> {
        shared_mcp_owner::enable(config, service.clone())?;
        Ok(Self(service))
    }

    /// The handover retries sleep and starting children blocks: keep both off
    /// the async workers that serve the daemon.
    async fn enable_blocking(
        config: &DaemonConfig,
        service: Arc<SharedMcpService>,
    ) -> Result<Self, String> {
        let config = config.clone();
        tokio::task::spawn_blocking(move || Self::enable(&config, service))
            .await
            .map_err(|error| format!("shared MCP ownership task failed: {error}"))?
    }
}

impl Drop for SharedMcpOwnerGuard {
    fn drop(&mut self) {
        self.0.stop_health_check();
        self.0.stop_all();
    }
}

async fn async_main(worker_threads: usize) -> anyhow::Result<()> {
    let args = Args::parse();
    let _log_guard = logging::init(args.data_dir.as_deref(), args.runtime_dir.as_deref())?;
    let previous_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(location) = info.location() {
            tracing::error!(
                file = location.file(),
                line = location.line(),
                "daemon worker panicked; inspect reader lifecycle diagnostics"
            );
        }
        previous_panic_hook(info);
    }));
    let token = args.token.unwrap_or_else(generate_token);
    let addr = SocketAddr::new(args.host, args.port);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let local_addr = listener.local_addr()?;

    // 剥掉 Windows `\\?\` verbatim 前缀：该值会作为 default_cwd 回落给缺少
    // project_path 的会话（server.rs 的 spawn 路径），带前缀会让 cmd.exe 把 CLI
    // 启到 C:\Windows。详见 docs/35-unc-path-contamination.md。
    let cwd = simplify_path(
        std::fs::canonicalize(&args.cwd).unwrap_or_else(|_| std::path::PathBuf::from(&args.cwd)),
    );
    let cwd_str = cwd.to_string_lossy().to_string();

    let daemon_paths = resolve_daemon_paths(args.data_dir.as_deref());
    // --config-path（app 显式传入，保证与 app 写的是同一份文件）优先，
    // 否则回退到 data_dir 推导；settings_service 同时供 backend 与 reaper 使用。
    let settings_service = Arc::new(
        match args
            .config_path
            .as_ref()
            .or(daemon_paths.config_path.as_ref())
        {
            Some(path) => SettingsService::new_with_config_path(path.clone()),
            None => SettingsService::new(),
        },
    );
    cc_panes_core::services::account_dirs::register_settings_source(&settings_service);
    let ws_emitter = Arc::new(WsEmitter::new());
    let TerminalParts {
        terminal_backend,
        output_store,
        terminal_service,
        ssh_credential_service,
        app_paths,
        host_seed,
    } = create_terminal_backend(
        args.data_dir.as_deref(),
        daemon_paths,
        ws_emitter.clone(),
        settings_service.clone(),
    );
    ws_emitter.set_output_store(output_store.clone());
    // 显式持到最终 flush：store 内部是 Weak（强引用会与 emitter 成环）。它现在
    // 之所以还能 upgrade，只是因为 session_reaper 线程恰好握着强引用——把最终
    // 落盘的正确性挂在旁路线程的存活上太脆。
    let _terminal_service_guard = terminal_service;
    let ssh_credential_service_for_host = ssh_credential_service.clone();
    let config = DaemonConfig::new(
        token,
        local_addr,
        terminal_backend.clone(),
        ssh_credential_service,
        ws_emitter,
        cwd_str.clone(),
    );
    let shutdown_rx = config.shutdown_signal();
    let host_launch = orchestrator_host::HostLaunch::from_args(
        &args.orchestrator,
        std::env::var(orchestrator_host::DAEMON_ORCHESTRATOR_ENV)
            .ok()
            .as_deref(),
        running_under_wsl(),
    );
    let background = settings_service
        .get_settings()
        .orchestrator
        .background
        .effective();
    if host_launch.static_ineligibility().is_none() {
        config
            .orchestrator()
            .enable_notice_store(app_paths.data_dir());
        config
            .orchestrator()
            .enable_exit_queue(app_paths.data_dir());
    }
    let shared_owner = if host_launch.static_ineligibility().is_none()
        && !settings_service
            .get_settings()
            .orchestrator
            .desktop_is_host()
        && background.shared_mcp
    {
        match SharedMcpOwnerGuard::enable_blocking(&config, host_seed.shared_mcp.clone()).await {
            Ok(owner) => Some(owner),
            Err(error) => {
                tracing::warn!(%error,"shared MCP ownership unavailable");
                None
            }
        }
    } else {
        None
    };

    if shared_owner.is_some() {
        // Reaping shared children must not block the lease heartbeat. The
        // supervisor refreshes the settings snapshot on every election cycle.
        let daemon = config.clone();
        let prefs = settings_service.clone();
        let mut shutdown = config.shutdown_signal();
        tokio::spawn(async move {
            while crate::shared_mcp_owner::active(&daemon) {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
                let daemon = daemon.clone();
                let prefs = prefs.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if prefs.reload_from_disk().is_ok() {
                        shared_mcp_owner::revoke_if_disabled(&daemon, &prefs);
                    }
                })
                .await;
            }
        });
    }

    let web_owner = if host_launch.static_ineligibility().is_none() {
        args.runtime_dir.as_deref().map(|runtime| {
            web_companion::install(
                &config,
                app_paths.clone(),
                settings_service.clone(),
                runtime,
            )
        })
    } else {
        None
    };
    if let Some(runtime_dir) = args.runtime_dir {
        let manifest = write_manifest(&runtime_dir, &config)?;
        info!(path = %manifest.display(), "daemon manifest written");
        // 周期自检：被新 daemon 取代即优雅退出，manifest 丢失则自愈重写。
        self_check::spawn_manifest_self_check(runtime_dir, config.clone());
    }
    // 桌面主程序在创建会话前把读好的供应商密钥推到这里（与 SSH 密码同一条路）。
    config.set_provider_secret_store(_terminal_service_guard.provider_secret_store());
    // create_session 前限频重读 config.toml：app 改了并行度/性能设置，新会话立即生效。
    config.set_settings_service(settings_service.clone());
    // 编排宿主（route B S8a）：默认 `desktop` 下桌面不传 `--orchestrator-host`，这里只记
    // 「disabled」，不打开 data.db、不碰租约和端口。
    let acp = Arc::new(std::sync::OnceLock::new());
    // 任期工具面的进程级对象（S8b-1）：只是把已构造好的 `Arc` 收拢起来；默认 `desktop` 下
    // supervisor 不起，它们一次也不会被任期用到。
    let seed = Arc::new(orchestrator_host::HostSeed {
        follow_background: true,
        im_enabled: background.im,
        bots_enabled: background.bots,
        bots: Default::default(),
        automations_enabled: background.automations,
        prepared_engines: background.prepared_engines,
        acp_runtime: tokio::runtime::Handle::current(),
        acp: acp.clone(),
        acp_enabled: background.acp,
        daemon: config.clone(),
        control: config.orchestrator().clone(),
        app_paths: app_paths.clone(),
        settings: settings_service.clone(),
        terminal_service: _terminal_service_guard.clone(),
        terminal_backend,
        provider_service: host_seed.provider_service,
        launch_profile_service: host_seed.launch_profile_service,
        external_skill_registry: host_seed.external_skill_registry,
        workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        ssh_credentials: ssh_credential_service_for_host,
        events: Arc::new(control_notifier::ControlEventEmitter::new(
            config.ws_emitter(),
        )),
    });
    seed.register_busy_probes();
    let orchestrator_host = orchestrator_host::start(
        host_launch,
        app_paths.data_dir().to_path_buf(),
        app_paths.database_path(),
        seed,
        config.orchestrator().clone(),
        config.shutdown_signal(),
    );
    // 孤儿会话回收：无人查看超过 TTL（设置可调，0=禁用）的会话按 FIFO 回收。
    // agent 工作时阻止系统空闲休眠（会话在 daemon 里跑，关掉桌面窗口也照样生效）。
    keep_awake::spawn_keep_awake(config.clone(), settings_service.clone());
    session_reaper::spawn_session_reaper(config.clone(), settings_service);
    // 补拍周期扫描（M3b-2）：delta 超阈值的会话经 control 催前端重拍照片。
    checkpoint_monitor::spawn_checkpoint_monitor(
        _terminal_service_guard.clone(),
        config.ws_emitter(),
    );

    info!(
        addr = %local_addr,
        cwd = cwd_str,
        tokio_workers = worker_threads,
        "CC-Panes daemon listening"
    );
    if let Some(web) = &web_owner {
        web.supervise();
    }
    let serve_result = axum::serve(listener, server::router(config))
        .with_graceful_shutdown(server::wait_for_shutdown(shutdown_rx))
        .await;
    // 关停时会话仍活着（PTY 交给 Job/内核清理），缓冲只在本进程内存里——
    // 不在这里落盘，下次启动就没有任何可重放的历史。
    // 必须先于 `?` 传播 serve 错误：serve 异常退出恰恰是最需要保住历史的场景。
    output_store.persist_all();
    if let Some(web) = web_owner {
        web.shutdown().await;
    }
    // 宿主先按 §3.3 排空、关编排监听、退役 manifest、释放租约，进程才退出。
    if let Some(host) = orchestrator_host {
        host.join(
            orchestrator_host::HostTimings::production().drain_deadline + Duration::from_secs(15),
        )
        .await;
    }
    if let Some(service) = acp.get() {
        service.cleanup_all().await;
    }
    drop(shared_owner);
    serve_result?;
    Ok(())
}

/// 编排宿主任期要用、在 `create_terminal_backend` 里顺手构造好的进程级对象（docs/123 §8.4.1
/// `HostSeed`）。
struct HostSeedParts {
    shared_mcp: Arc<SharedMcpService>,
    provider_service: Arc<ProviderService>,
    launch_profile_service: Arc<LaunchProfileService>,
    external_skill_registry: Arc<ExternalSkillRegistry>,
}

struct TerminalParts {
    terminal_backend: Arc<dyn TerminalBackend>,
    output_store: Arc<SessionOutputStore>,
    terminal_service: Arc<TerminalService>,
    ssh_credential_service: Arc<SshCredentialService>,
    app_paths: Arc<AppPaths>,
    host_seed: HostSeedParts,
}

fn create_terminal_backend(
    explicit_data_dir: Option<&str>,
    daemon_paths: DaemonPathResolution,
    ws_emitter: Arc<WsEmitter>,
    settings_service: Arc<SettingsService>,
) -> TerminalParts {
    let settings_data_dir = settings_service.get_settings().general.data_dir;
    let data_dir = resolve_data_dir(explicit_data_dir, settings_data_dir, &daemon_paths);
    let app_paths = Arc::new(AppPaths::new(data_dir));
    info!(
        data_dir = %app_paths.data_dir().display(),
        source = daemon_paths.source,
        "CC-Panes daemon data directory resolved"
    );
    // daemon 是「跟随者」：只读 providers.json，不迁移、不写钥匙串。密钥优先用主程序推来的
    // 临时值；没推（如 cc-panes-web 直连 daemon）时才自己读钥匙串——和 SSH 密码的回退一致。
    let provider_service = Arc::new(ProviderService::follower(
        app_paths.providers_path(),
        Arc::new(ProviderSecretStore::system()),
    ));
    let cli_registry = Arc::new(CliToolRegistry::with_builtin_adapters());
    let external_skill_registry = Arc::new(ExternalSkillRegistry::new(cli_registry.clone()));
    let launch_profile_service = Arc::new(LaunchProfileService::new_with_external_skill_registry(
        app_paths.launch_profiles_path(),
        external_skill_registry.clone(),
    ));
    let shared_mcp_service = Arc::new(SharedMcpService::new(&app_paths));
    let host_seed = HostSeedParts {
        shared_mcp: shared_mcp_service.clone(),
        provider_service: provider_service.clone(),
        launch_profile_service: launch_profile_service.clone(),
        external_skill_registry,
    };
    let workspace_service = Arc::new(WorkspaceService::new(app_paths.workspaces_dir()));
    let project_cli_hooks_service = Arc::new(ProjectCliHooksService::new(cli_registry.clone()));
    let ssh_credential_service = Arc::new(SshCredentialService::new());

    let terminal_service = Arc::new(TerminalService::new(
        settings_service,
        provider_service,
        app_paths.clone(),
        cli_registry,
        project_cli_hooks_service,
        ssh_credential_service.clone(),
    ));
    terminal_service.set_workspace_service(workspace_service);
    terminal_service.set_shared_mcp_service(shared_mcp_service);
    terminal_service.set_launch_profile_service(launch_profile_service);
    terminal_service.set_emitter(ws_emitter.clone());
    // 不再是 NoopNotifier：会话副作用经 control 通道回到桌面，见 control_notifier。
    terminal_service.set_notifier(Arc::new(ControlSessionNotifier::new(ws_emitter)));

    let output_store = Arc::new(SessionOutputStore::new(
        &terminal_service,
        app_paths.clone(),
    ));
    TerminalParts {
        terminal_backend: Arc::new(InProcessTerminalBackend::new(terminal_service.clone())),
        output_store,
        terminal_service,
        ssh_credential_service,
        app_paths,
        host_seed,
    }
}

impl Default for Args {
    fn default() -> Self {
        Self {
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: 0,
            token: None,
            runtime_dir: None,
            cwd: ".".to_string(),
            data_dir: None,
            config_path: None,
            orchestrator: orchestrator_host::HostArgs::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_windows_keeps_path_verbatim() {
        // 原生 Windows daemon：不翻译，保持 C:\... 原样。
        assert_eq!(
            normalize_host_path(r"C:\Users\x\.cc-panes", false),
            PathBuf::from(r"C:\Users\x\.cc-panes")
        );
    }

    #[test]
    fn under_wsl_translates_to_mnt() {
        // WSL 内 daemon：Windows 路径翻译成 /mnt/c/...。
        assert_eq!(
            normalize_host_path(r"C:\Users\x\.cc-panes", true),
            PathBuf::from("/mnt/c/Users/x/.cc-panes")
        );
    }

    #[test]
    fn under_wsl_non_windows_path_kept() {
        // WSL 内已是 posix 路径：保持原样。
        assert_eq!(
            normalize_host_path("/home/x/.cc-panes", true),
            PathBuf::from("/home/x/.cc-panes")
        );
    }
}
