mod browser_trust;
mod data_db_guard;
mod db_access;
mod db_open;
mod managed_companion;
mod push;
mod route_policy;
mod routes;
mod shutdown;
mod state;
mod web_auth;
mod websocket_access;
mod ws_emitter;
mod ws_handler;

use std::{net::SocketAddr, path::PathBuf, process::Command, sync::Arc};

use cc_cli_adapters::CliToolRegistry;
use cc_panes_core::{
    events::{EventEmitter, NoopNotifier},
    repository::{
        HistoryRepository, ProjectRepository, RunnerRepository, SessionIndexRepository,
        SpecRepository, TaskBindingRepository, TodoRepository, UsageStatsRepository,
    },
    services::{
        DaemonTerminalBackend, DeviceTokenService, FileSystemService, HistoryService,
        InProcessTerminalBackend, JournalService, LaunchHistoryService, LaunchProfileService,
        LayoutSnapshotService, McpConfigService, PlanService, ProcessMonitorService,
        ProjectCliHooksService, ProjectService, ProviderService, QuickCommandService,
        RunnerService, SessionIndexService, SessionRestoreService, SettingsService,
        SharedMcpService, SkillService, SpecService, SshCredentialService, SshMachineService,
        TaskBindingService, TerminalBackend, TerminalDaemonClient, TerminalService, TodoService,
        UsageStatsService, UserSkillService, WorkspaceService, WorktreeService,
    },
    utils::{simplify_path, tokio_worker_threads_from_env, AppPaths, APP_DIR_NAME},
};
use clap::Parser;
use tracing::info;

use crate::state::{AppState, TerminalOutputMode};
use crate::ws_emitter::WsEmitter;

#[derive(Parser, Debug)]
#[command(name = "cc-panes-web", about = "CC-Panes Web terminal server")]
struct Args {
    /// Port to listen on
    #[arg(short, long, default_value_t = 8080)]
    port: u16,

    /// Host address to bind. Defaults to 127.0.0.1 unless LAN access is enabled in settings.
    #[arg(long)]
    host: Option<String>,

    /// Default working directory for new terminal sessions
    #[arg(long, default_value = ".")]
    cwd: String,

    /// Default shell (auto-detect if not specified)
    #[arg(long)]
    shell: Option<String>,

    /// Data directory for cc-panes config/db. Defaults to the desktop dev/release data dir.
    #[arg(long, global = true)]
    data_dir: Option<String>,

    /// Daemon-managed companion only. Use the same policy file as the desktop.
    #[arg(long, hide = true, requires = "daemon_manifest")]
    managed_config: Option<PathBuf>,

    /// Server mode for remote machines: binds loopback only (reach it through an SSH tunnel)
    /// and implies --require-token. See docs/111-multi-device.md.
    #[arg(long)]
    headless: bool,

    /// Reject every unauthenticated request, including loopback ones, unless a web password
    /// is configured. Other CC-Panes devices authenticate with `token create` tokens.
    #[arg(long)]
    require_token: bool,

    /// Connect terminal operations to an existing cc-panes-daemon manifest.
    #[arg(long, env = "CCPANES_TERMINAL_DAEMON_MANIFEST")]
    daemon_manifest: Option<String>,

    /// Act under the desktop app's daemon write-lease identity. Set by the CC-Panes desktop
    /// app when it spawns this server as its companion, so browser/phone writes count as the
    /// same install instead of "another CC-Panes instance". Standalone servers leave it unset.
    #[arg(long, env = "CCPANES_APP_INSTANCE_ID")]
    app_instance_id: Option<String>,

    /// Mark this process as the desktop app's companion web server. The desktop always sets
    /// `CCPANES_WEB_COMPANION=1` instead; either one makes `--db-mode auto` open data.db as a
    /// follower (never migrates; read-only until the desktop has upgraded the schema).
    #[arg(long)]
    companion: bool,

    /// How to open data.db (docs/123 S2b). `auto`: follower when spawned by the desktop app,
    /// migrate-on-open when standalone. `migrate` is the fallback switch that restores the old
    /// migrate-on-open behaviour; `follower` forces follower mode.
    #[arg(long, env = db_open::DB_MODE_ENV, value_enum, default_value_t = db_open::DbMode::Auto)]
    db_mode: db_open::DbMode,

    #[command(subcommand)]
    command: Option<CliCommand>,
}

#[derive(clap::Subcommand, Debug)]
enum CliCommand {
    /// Manage device tokens used by other CC-Panes installations to connect here.
    Token {
        #[command(subcommand)]
        action: TokenAction,
    },
    /// Print version information as JSON (used by remote deploy to detect upgrades).
    Version,
}

#[derive(clap::Subcommand, Debug)]
enum TokenAction {
    /// Create a token. Prints the token once; it cannot be shown again.
    Create {
        /// Name of the device that will use the token
        #[arg(long, default_value = "device")]
        name: String,
        /// Print a JSON object instead of the bare token
        #[arg(long)]
        json: bool,
    },
    /// List tokens (without secrets)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Revoke a token by id or device name
    Revoke { id: String },
}

struct WebPathResolution {
    default_data_dir: Option<String>,
    config_path: Option<PathBuf>,
    source: &'static str,
}

#[cfg(not(windows))]
fn bind_non_inheritable_listener(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let listener = std::net::TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(listener)
}

#[cfg(windows)]
fn bind_non_inheritable_listener(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};

    // Socket::new uses WSASocketW with OVERLAPPED and NO_HANDLE_INHERIT on Windows.
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;
    tokio::net::TcpListener::from_std(socket.into())
}

fn resolve_web_paths(explicit_data_dir: Option<&str>) -> WebPathResolution {
    if let Some(dir) = non_empty_path(explicit_data_dir) {
        let path = normalize_current_host_path(dir);
        let config_path = path.join("config.toml");
        return WebPathResolution {
            default_data_dir: Some(path.to_string_lossy().to_string()),
            config_path: Some(config_path),
            source: "cli",
        };
    }

    if let Some(dir) = non_empty_path(std::env::var("CCPANES_WEB_DATA_DIR").ok().as_deref()) {
        let path = normalize_current_host_path(dir);
        let config_path = path.join("config.toml");
        return WebPathResolution {
            default_data_dir: Some(path.to_string_lossy().to_string()),
            config_path: Some(config_path),
            source: "env",
        };
    }

    if let Some(path) = detect_windows_desktop_app_dir() {
        return WebPathResolution {
            config_path: Some(path.join("config.toml")),
            default_data_dir: Some(path.to_string_lossy().to_string()),
            source: "windows-desktop",
        };
    }

    WebPathResolution {
        default_data_dir: None,
        config_path: None,
        source: "app-default",
    }
}

fn resolve_data_dir(
    explicit_data_dir: Option<&str>,
    settings_data_dir: Option<String>,
    web_paths: &WebPathResolution,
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
    web_paths.default_data_dir.clone()
}

/// `--companion` 与环境里的随附标记任一成立即算随附。
fn with_companion_marker(mut args: Args, env_marker: bool) -> Args {
    args.companion |= env_marker;
    args
}

/// `--db-mode` 加上「是不是桌面随附」得出实际打开方式（docs/123 S2b）。
fn effective_db_mode(args: &Args) -> db_open::EffectiveDbMode {
    args.db_mode.resolve(args.companion)
}

fn non_empty_path(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn normalize_current_host_path(path: &str) -> PathBuf {
    // Only translate a Windows-style path (C:\...) into a WSL mount path
    // (/mnt/c/...) when we are actually running inside WSL. On native Windows
    // the incoming path is already correct and must be preserved verbatim —
    // converting it to /mnt/c/... would point at a non-existent location.
    if running_under_wsl() {
        if let Some(wsl_path) = windows_path_to_wsl_path(path) {
            return wsl_path;
        }
    }
    PathBuf::from(path)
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
    let output = Command::new("cmd.exe")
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

/// 与服务启动时相同的数据目录解析（CLI 参数 > 环境变量 > 设置 > 默认）。
fn resolve_cli_data_dir(explicit_data_dir: Option<&str>) -> PathBuf {
    let web_paths = resolve_web_paths(explicit_data_dir);
    let settings_service = match &web_paths.config_path {
        Some(path) => SettingsService::new_with_config_path(path.clone()),
        None => SettingsService::new(),
    };
    let settings_data_dir = settings_service.get_settings().general.data_dir;
    let data_dir = resolve_data_dir(explicit_data_dir, settings_data_dir, &web_paths);
    AppPaths::new(data_dir).data_dir().to_path_buf()
}

fn run_cli_command(command: CliCommand, data_dir: Option<&str>) -> anyhow::Result<()> {
    match command {
        CliCommand::Version => {
            println!(
                "{}",
                serde_json::json!({
                    "name": "cc-panes-web",
                    "version": env!("CC_PANES_APP_VERSION"),
                    "os": std::env::consts::OS,
                    "arch": std::env::consts::ARCH,
                })
            );
            Ok(())
        }
        CliCommand::Token { action } => {
            let tokens = DeviceTokenService::in_data_dir(&resolve_cli_data_dir(data_dir));
            match action {
                TokenAction::Create { name, json } => {
                    let (record, token) = tokens.create(&name)?;
                    if json {
                        println!(
                            "{}",
                            serde_json::json!({ "id": record.id, "name": record.name, "token": token })
                        );
                    } else {
                        println!("{token}");
                    }
                }
                TokenAction::List { json } => {
                    let list = tokens.list();
                    if json {
                        println!("{}", serde_json::to_string(&list)?);
                    } else if list.is_empty() {
                        println!("(no device tokens)");
                    } else {
                        for record in list {
                            println!(
                                "{}  {}  {}…  {}",
                                record.id, record.name, record.hint, record.created_at
                            );
                        }
                    }
                }
                TokenAction::Revoke { id } => {
                    let removed = tokens.revoke(&id)?;
                    if removed == 0 {
                        anyhow::bail!("no device token matches '{id}'");
                    }
                    println!("revoked {removed} token(s)");
                }
            }
            Ok(())
        }
    }
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    let _keychain_ui = cc_panes_core::utils::macos_privacy::suppress_background_keychain_ui()?;
    // 必须在 runtime（多线程）起来之前：读取并从环境里删掉桌面端下发的控制令牌。
    web_auth::install_control_token_from_env();
    // 同样必须在 runtime 之前：读完即从环境删掉，不让 web 拉起的进程继承随附标记。
    let args = with_companion_marker(Args::parse(), db_open::take_companion_marker_from_env());
    if let Some(command) = args.command {
        return run_cli_command(command, args.data_dir.as_deref());
    }
    // 不用 `#[tokio::main]`：默认 worker = 逻辑核数，I/O 转发型进程没必要起 32 条。
    // 收口到 2..=8（默认 4，`CC_PANES_TOKIO_WORKERS` 可调）。
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(tokio_worker_threads_from_env())
        .enable_all()
        .thread_name("cc-panes-web-tokio")
        .build()?;
    runtime.block_on(async_main(args))
}

async fn async_main(args: Args) -> anyhow::Result<()> {
    // Initialize logging
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "cc_panes_web=info,cc_panes_core=info".into()),
        )
        .init();

    routes::device::mark_started();
    let require_token = args.headless || args.require_token;

    // Resolve cwd to absolute path；剥掉 Windows `\\?\` verbatim 前缀：该值会作为
    // default_cwd 回落给缺少 project_path 的会话（routes/terminal.rs），带前缀会让
    // cmd.exe 把 CLI 启到 C:\Windows。详见 docs/35-unc-path-contamination.md。
    let cwd = simplify_path(
        std::fs::canonicalize(&args.cwd).unwrap_or_else(|_| std::path::PathBuf::from(&args.cwd)),
    );
    let cwd_str = cwd.to_string_lossy().to_string();

    let mut web_paths = resolve_web_paths(args.data_dir.as_deref());
    if let Some(config) = &args.managed_config {
        managed_companion::watch_parent(args.companion, config)?;
        web_paths.config_path = Some(config.clone());
    }
    let settings_service = Arc::new(match &web_paths.config_path {
        Some(path) => SettingsService::new_with_config_path(path.clone()),
        None => SettingsService::new(),
    });
    if args.managed_config.is_some() {
        settings_service.reload_from_disk()?;
        let settings = settings_service.get_settings();
        anyhow::ensure!(
            !settings.orchestrator.desktop_is_host() && settings.web_access.enabled,
            "background Web access is disabled"
        );
    }
    let loaded_settings = settings_service.get_settings();
    let settings_data_dir = loaded_settings.general.data_dir.clone();
    let data_dir = resolve_data_dir(args.data_dir.as_deref(), settings_data_dir, &web_paths);
    let app_paths = Arc::new(AppPaths::new(data_dir));
    info!(
        data_dir = %app_paths.data_dir().display(),
        source = web_paths.source,
        "CC-Panes Web data directory resolved"
    );
    let opened_database = db_open::open_web_database(
        &app_paths.database_path(),
        effective_db_mode(&args),
        cc_panes_core::repository::HostPlatform::detect(),
    )?;
    info!(
        mode = ?opened_database.mode,
        status = ?opened_database.access.status(),
        on_drvfs = opened_database.on_drvfs,
        "CC-Panes Web database opened"
    );
    let db_mode = opened_database.mode;
    let db_access = opened_database.access;
    let database = opened_database.database;
    let project_repo = Arc::new(ProjectRepository::new(database.clone()));
    let todo_repo = Arc::new(TodoRepository::new(database.clone()));
    let spec_repo = Arc::new(SpecRepository::new(database.clone()));
    let writer = if args.companion || db_mode == db_open::EffectiveDbMode::Follower {
        cc_panes_core::repository::OrchestrationWriter::managed(app_paths.data_dir())
    } else {
        cc_panes_core::repository::OrchestrationWriter::default()
    };
    let task_binding_repo = Arc::new(TaskBindingRepository::with_writer(database.clone(), writer));
    let history_repo = Arc::new(HistoryRepository::new(database.clone()));
    let runner_repo = Arc::new(RunnerRepository::new(database.clone()));
    let usage_stats_repo = Arc::new(UsageStatsRepository::new(database.clone()));
    let session_index_repo = Arc::new(SessionIndexRepository::new(database.clone()));
    let workspace_service = Arc::new(WorkspaceService::new(app_paths.workspaces_dir()));
    let project_service = Arc::new(ProjectService::new(project_repo));
    let todo_service = Arc::new(TodoService::new(todo_repo));
    let spec_service = Arc::new(SpecService::new(spec_repo, todo_service.clone()));
    let task_binding_service = Arc::new(TaskBindingService::new(task_binding_repo));
    let task_verification_service =
        Arc::new(cc_panes_core::services::TaskVerificationService::new(
            app_paths.data_dir().to_path_buf(),
            task_binding_service.clone(),
        ));
    let fork_review_service = Arc::new(cc_panes_core::services::ForkReviewService::new(
        app_paths.data_dir().to_path_buf(),
    ));
    let launch_history_service = Arc::new(LaunchHistoryService::new(history_repo));
    let layout_snapshot_service = Arc::new(LayoutSnapshotService::new(database.clone()));
    let session_restore_service = Arc::new(SessionRestoreService::new(
        database.clone(),
        app_paths.clone(),
    ));
    let history_service = Arc::new(HistoryService::new());
    history_service.set_protected_roots(vec![app_paths.data_dir().to_path_buf()]);
    let worktree_service = Arc::new(WorktreeService::new());
    let process_monitor_service = Arc::new(ProcessMonitorService::new());
    let runner_service = Arc::new(RunnerService::new(
        runner_repo,
        process_monitor_service.clone(),
    ));
    // 有系统钥匙串就用（与 SSH 密码一致）；没有（无界面 Linux、关掉 secret-service 特性的
    // 构建）时密钥留在 providers.json 并标为 `file`。
    let provider_service = Arc::new(ProviderService::with_secret_store(
        app_paths.providers_path(),
        Arc::new(cc_panes_core::services::ProviderSecretStore::system()),
    ));
    let filesystem_service = Arc::new(FileSystemService::new());
    let mcp_config_service = Arc::new(McpConfigService::with_paths(app_paths.clone()));
    let shared_mcp_service = Arc::new(SharedMcpService::new(&app_paths));
    let skill_service = Arc::new(SkillService::new());
    let plan_service = Arc::new(PlanService::new(
        app_paths.clone(),
        workspace_service.clone(),
    ));
    let cli_registry = Arc::new(CliToolRegistry::with_builtin_adapters());
    let project_cli_hooks_service = Arc::new(ProjectCliHooksService::new(cli_registry.clone()));
    let journal_service = Arc::new(JournalService::new(app_paths.workspaces_dir()));
    let ssh_credential_service = Arc::new(SshCredentialService::new());
    let ssh_machine_service = Arc::new(SshMachineService::new(
        app_paths.data_dir().join("ssh-machines.json"),
        ssh_credential_service.clone(),
    ));
    let external_skill_registry = Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
        cli_registry.clone(),
    ));
    let launch_profile_service = Arc::new(LaunchProfileService::new_with_external_skill_registry(
        app_paths.launch_profiles_path(),
        external_skill_registry.clone(),
    ));
    let quick_command_service = Arc::new(QuickCommandService::new(app_paths.quick_commands_path()));
    let memory_db_path =
        app_paths.memory_db_path(loaded_settings.general.memory_db_path.as_deref());
    info!(path = %memory_db_path.display(), "memory db resolved");
    let memory_service = Arc::new(db_open::open_memory_service(
        &memory_db_path,
        &app_paths.database_path(),
        db_mode,
        &state::STORAGE_HEALTH,
    ));
    let user_skill_service = Arc::new(UserSkillService::new(app_paths.user_skills_dir()));
    let skill_library_service = Arc::new(cc_panes_core::services::SkillLibraryService::new(
        &app_paths,
        Some(launch_profile_service.clone()),
    ));
    let usage_stats_service = Arc::new(UsageStatsService::new_with_provider_and_settings(
        usage_stats_repo,
        launch_history_service.clone(),
        provider_service.clone(),
        settings_service.clone(),
    ));
    // 后台写库任务每个周期问一次 data.db 是否可写（docs/123 S2b，Codex S2 #10）；
    // migrate 模式恒可写，与之前相同。
    usage_stats_service.set_background_write_gate(db_access.background_gate());
    usage_stats_service.start_background_tasks();
    let session_index_service = Arc::new(SessionIndexService::new_with_settings(
        session_index_repo,
        launch_history_service.clone(),
        workspace_service.clone(),
        settings_service.clone(),
    ));
    session_index_service.set_provider_service(provider_service.clone());
    // 会话列表（Claude / Codex 历史）也扫各登录账号目录；按会话 id 查找时还看设置里的额外账号目录。
    cc_panes_core::services::login_account::register_account_root_source(&provider_service);
    cc_panes_core::services::account_dirs::register_settings_source(&settings_service);
    session_index_service.set_background_write_gate(db_access.background_gate());
    session_index_service.start_background_tasks();
    if db_access.is_restricted() {
        db_access.spawn_refresher(db_access::REFRESH_INTERVAL);
    }

    let device_tokens = Arc::new(DeviceTokenService::in_data_dir(app_paths.data_dir()));
    routes::attachments::init_dir(app_paths.data_dir());
    let transfer_service = routes::transfers::init(app_paths.data_dir());
    let ws_emitter = Arc::new(WsEmitter::new());
    let backend_config = BackendConfig {
        app_paths: app_paths.clone(),
        settings_service: settings_service.clone(),
        provider_service: provider_service.clone(),
        spec_service: spec_service.clone(),
        workspace_service: workspace_service.clone(),
        shared_mcp_service: shared_mcp_service.clone(),
        launch_profile_service: launch_profile_service.clone(),
        ssh_credential_service,
        cli_registry: cli_registry.clone(),
        daemon_manifest: args.daemon_manifest,
        app_instance_id: args.app_instance_id,
    };
    let backend_state = create_terminal_backend(backend_config, ws_emitter.clone())?;

    // 留一份 backend 句柄给优雅关闭路径：收到 Ctrl-C / SIGTERM 时先把本进程持有的
    // PTY 子进程收干净，再退出。这是**协作式快路径**；父进程（CC-Panes）另有
    // OS 级 job/进程组兜底（src-tauri/src/services/process_guard.rs），
    // 覆盖本进程来不及响应信号的异常路径。两者是互补而非重复。
    let shutdown_backend = backend_state.backend.clone();
    let owns_sessions = backend_state.owns_sessions;

    push::init(
        app_paths.data_dir(),
        backend_state.backend.clone(),
        launch_history_service.clone(),
        device_tokens.clone(),
        task_binding_service.clone(),
    );
    // 文件传输：推送新的 toPhone（桌面 app 建的也算）+ 过期清理（docs/119）
    routes::transfers::spawn_background(transfer_service, device_tokens.clone());

    let state = AppState {
        terminal_backend: backend_state.backend,
        workspace_service,
        project_service,
        provider_service: provider_service.clone(),
        settings_service,
        filesystem_service,
        todo_service,
        spec_service,
        task_binding_service,
        task_verification_service,
        fork_review_service,
        launch_history_service,
        layout_snapshot_service,
        launch_profile_service,
        quick_command_service,
        memory_service,
        ssh_machine_service,
        session_restore_service,
        history_service,
        worktree_service,
        runner_service,
        process_monitor_service,
        project_cli_hooks_service,
        journal_service,
        cli_registry,
        mcp_config_service,
        shared_mcp_service,
        skill_service,
        plan_service,
        external_skill_registry,
        user_skill_service,
        skill_library_service,
        usage_stats_service,
        session_index_service,
        ws_emitter: ws_emitter.clone(),
        web_auth: Arc::new(web_auth::WebAuthStore::with_device_tokens(
            device_tokens.clone(),
            require_token,
        )),
        default_cwd: cwd_str.clone(),
        output_mode: backend_state.output_mode,
        acp_host: Arc::new(routes::acp::AcpHost::from_data_dir(
            app_paths.data_dir().to_path_buf(),
        )),
        db_access,
        data_db_guard: data_db_guard::DataDbGuard::new(app_paths.data_dir()),
    };

    let app = routes::build_router(state);

    // 只认凭据的服务（headless / --require-token）每个请求都要鉴权，可以显式绑定非回环地址
    // （例如 Docker 里的 0.0.0.0）；headless 未指定 --host 时只绑回环，经 SSH 隧道访问。
    let host = if require_token {
        args.host.unwrap_or_else(|| "127.0.0.1".to_string())
    } else {
        resolve_bind_host(args.host, &loaded_settings.web_access)?
    };
    let addr: SocketAddr = format!("{host}:{}", args.port).parse()?;
    info!(addr = %addr, cwd = cwd_str, "CC-Panes Web starting");

    let listener = bind_non_inheritable_listener(addr)?;
    info!("Listening on http://{}", addr);
    if require_token {
        let local_addr = listener.local_addr().unwrap_or(addr);
        info!(
            endpoint = %format!("http://{local_addr}"),
            version = env!("CC_PANES_APP_VERSION"),
            device_tokens = device_tokens.list().len(),
            "headless mode: device token required (create one with `cc-panes-web token create`)"
        );
    }

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    shutdown::cleanup(shutdown_backend.as_ref(), owns_sessions);
    Ok(())
}

/// 收到 Ctrl-C（全平台）或 SIGTERM（Unix）时 resolve。
///
/// Windows 上父进程走的是 `TerminateJobObject`（Win32 没有跨进程的优雅退出原语），
/// 本函数那条路径不会被触发——那里靠父进程的 Job 兜底。这里主要覆盖 Unix
/// 以及用户手动 Ctrl-C 的场景。
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "failed to install Ctrl-C handler");
            // 装不上处理器时不能立即返回：那等于"启动即关闭"。
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

/// 决定监听地址。安全约束：非回环绑定必须已启用认证并配置密码——
/// 无论来自设置（allow_lan）还是显式 `--host`，后者此前可绕过校验（硬失败而非静默回退，
/// 避免"以为暴露成功/实际没暴露"的认知错位）。
fn resolve_bind_host(
    explicit: Option<String>,
    web_access: &cc_panes_core::models::settings::WebAccessSettings,
) -> anyhow::Result<String> {
    let is_loopback = |host: &str| matches!(host, "127.0.0.1" | "::1" | "[::1]" | "localhost");
    match explicit {
        None => {
            // allow_devices：其他 CC-Panes 设备凭令牌访问；未带令牌的非回环请求仍被拒绝。
            if (web_access.allow_lan && web_access.auth_required()) || web_access.allow_devices {
                Ok("0.0.0.0".to_string())
            } else {
                Ok("127.0.0.1".to_string())
            }
        }
        Some(host) if is_loopback(host.trim()) => Ok(host),
        Some(host) => {
            // 与默认分支同口径：allow_devices 时也允许非回环绑定（桌面端就是这样显式传
            // `--host 0.0.0.0` 的）——未带有效设备令牌的非回环请求仍由 access_control 拒绝。
            if web_access.auth_required() || web_access.allow_devices {
                Ok(host)
            } else {
                anyhow::bail!(
                    "refusing to bind non-loopback host '{host}': web password is not configured \
                     and other devices are not allowed. Enable authentication and set a password \
                     (or allow other devices) in desktop settings, or remove --host."
                )
            }
        }
    }
}

struct BackendConfig {
    app_paths: Arc<AppPaths>,
    settings_service: Arc<SettingsService>,
    provider_service: Arc<ProviderService>,
    spec_service: Arc<SpecService>,
    workspace_service: Arc<WorkspaceService>,
    shared_mcp_service: Arc<SharedMcpService>,
    launch_profile_service: Arc<LaunchProfileService>,
    ssh_credential_service: Arc<SshCredentialService>,
    cli_registry: Arc<CliToolRegistry>,
    daemon_manifest: Option<String>,
    /// 桌面端随附启动时传入的宿主租约身份（见 `Args::app_instance_id`）。
    app_instance_id: Option<String>,
}

struct BackendState {
    owns_sessions: bool,
    backend: Arc<dyn TerminalBackend>,
    output_mode: TerminalOutputMode,
}

/// 本进程的续租线程丢租时（另一个实例强制抢占 / 租约过期被接手），经既有 per-session
/// WS 推 `{"type":"claim-lost"}` 给浏览器/手机端，与 Tauri 端的 `terminal-claim-lost` 同义。
/// 事件产生于本进程、不跨 daemon 边界，不进 `boundary_events` 契约表。
fn register_claim_lost_push(ws_emitter: Arc<WsEmitter>) {
    cc_panes_core::services::set_claim_lost_hook(Box::new(move |session_id| {
        if session_id.is_empty() {
            return;
        }
        let _ = ws_emitter.emit(
            "terminal-claim-lost",
            serde_json::json!({ "sessionId": session_id }),
        );
    }));
}

fn create_terminal_backend(
    mut config: BackendConfig,
    ws_emitter: Arc<WsEmitter>,
) -> anyhow::Result<BackendState> {
    if let Some(manifest_path) = config.daemon_manifest.take() {
        let mut client = TerminalDaemonClient::from_manifest_path(&manifest_path)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        // 桌面端的随附 web 服务与桌面是同一安装：共用桌面的租约身份，否则手机/浏览器
        // 经本进程写入会被 daemon 判成「另一个 CC-Panes 实例」(409)，本进程创建/接管的
        // 会话也会把桌面打成只读。独立部署（无此参数）保持进程级身份，照常互斥。
        if let Some(instance_id) = config
            .app_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            client = client.with_instance_id(instance_id);
            info!(instance_id, "sharing desktop daemon lease identity");
        }
        client
            .health()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        client
            .status()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        info!(
            manifest = manifest_path,
            "using cc-panes daemon terminal backend"
        );
        register_claim_lost_push(ws_emitter.clone());
        // 脱敏网关预检（docs/117）与桌面同口径：本进程的 TerminalService 只用来判定
        // 「这次启动该不该走网关」，不建会话；旧 daemon / 未看到开关时拒绝启动。
        let planner = create_in_process_terminal_service(config, ws_emitter);
        return Ok(BackendState {
            backend: Arc::new(
                DaemonTerminalBackend::new(client).with_redact_gateway_planner(Arc::new(
                    move |request| planner.launch_requires_redact_gateway(request),
                )),
            ),
            owns_sessions: false,
            output_mode: TerminalOutputMode::Polling,
        });
    }

    let terminal_service = create_in_process_terminal_service(config, ws_emitter);
    Ok(BackendState {
        backend: Arc::new(InProcessTerminalBackend::new(terminal_service)),
        owns_sessions: true,
        output_mode: TerminalOutputMode::Emitter,
    })
}

fn create_in_process_terminal_service(
    config: BackendConfig,
    ws_emitter: Arc<WsEmitter>,
) -> Arc<TerminalService> {
    let project_cli_hooks_service =
        Arc::new(ProjectCliHooksService::new(config.cli_registry.clone()));

    let terminal_service = Arc::new(TerminalService::new(
        config.settings_service,
        config.provider_service,
        config.app_paths,
        config.cli_registry,
        project_cli_hooks_service,
        config.ssh_credential_service,
    ));
    terminal_service.set_spec_service(config.spec_service);
    terminal_service.set_workspace_service(config.workspace_service);
    terminal_service.set_shared_mcp_service(config.shared_mcp_service);
    terminal_service.set_launch_profile_service(config.launch_profile_service);
    terminal_service.set_emitter(ws_emitter);
    terminal_service.set_notifier(Arc::new(NoopNotifier));
    terminal_service
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    /// S2b 回退开关：`--db-mode migrate` 恢复打开即迁移；不传时默认 `auto`。
    #[test]
    fn db_mode_flag_parses_and_defaults_to_auto() {
        let parse = |extra: &[&str]| {
            let mut argv = vec!["cc-panes-web"];
            argv.extend_from_slice(extra);
            Args::try_parse_from(argv).expect("parse args").db_mode
        };
        assert_eq!(parse(&["--db-mode", "migrate"]), db_open::DbMode::Migrate);
        assert_eq!(parse(&["--db-mode", "follower"]), db_open::DbMode::Follower);
        assert_eq!(parse(&["--db-mode", "auto"]), db_open::DbMode::Auto);
        assert!(Args::try_parse_from(["cc-panes-web", "--db-mode", "bogus"]).is_err());
        if std::env::var_os(db_open::DB_MODE_ENV).is_none() {
            assert_eq!(parse(&[]), db_open::DbMode::Auto);
        }
    }

    /// 随附（`--companion` 或桌面设的环境标记）默认 follower；独立部署照旧迁移；回退开关恢复迁移。
    #[test]
    fn db_mode_companion_follows_unless_the_fallback_switch_is_on() {
        let mode = |extra: &[&str]| {
            let mut argv = vec!["cc-panes-web"];
            argv.extend_from_slice(extra);
            effective_db_mode(&Args::try_parse_from(argv).expect("parse args"))
        };
        if std::env::var_os(db_open::DB_MODE_ENV).is_none() {
            assert_eq!(mode(&["--companion"]), db_open::EffectiveDbMode::Follower);
            // 只有 app instance id 不算随附（桌面只在 manifest 存在时才设它）。
            assert_eq!(
                mode(&["--app-instance-id", "app-1"]),
                db_open::EffectiveDbMode::Migrate
            );
            assert_eq!(mode(&[]), db_open::EffectiveDbMode::Migrate);
            let from_env = with_companion_marker(
                Args::try_parse_from(["cc-panes-web"]).expect("parse args"),
                true,
            );
            assert_eq!(
                effective_db_mode(&from_env),
                db_open::EffectiveDbMode::Follower
            );
        }
        assert_eq!(
            mode(&["--companion", "--db-mode", "migrate"]),
            db_open::EffectiveDbMode::Migrate
        );
        assert_eq!(
            mode(&["--db-mode", "follower"]),
            db_open::EffectiveDbMode::Follower
        );
    }

    fn test_dir(name: &str) -> String {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_millis();
        let path = std::env::temp_dir().join(format!("cc-panes-web-{name}-{millis}"));
        std::fs::create_dir_all(&path).expect("create temp dir");
        path.to_string_lossy().to_string()
    }

    fn test_backend_config(name: &str, daemon_manifest: Option<String>) -> BackendConfig {
        let root = test_dir(name);
        let app_paths = Arc::new(AppPaths::new(Some(root.clone())));
        let cli_registry = Arc::new(CliToolRegistry::new());
        let external_skill_registry = Arc::new(
            cc_panes_core::services::ExternalSkillRegistry::new(cli_registry.clone()),
        );
        let db = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
        let todo_service = Arc::new(TodoService::new(Arc::new(TodoRepository::new(db.clone()))));
        BackendConfig {
            app_paths: app_paths.clone(),
            settings_service: Arc::new(SettingsService::new_with_config_path(
                std::path::Path::new(&root).join("config.toml"),
            )),
            provider_service: Arc::new(ProviderService::new(
                std::path::Path::new(&root).join("providers.json"),
            )),
            spec_service: Arc::new(SpecService::new(
                Arc::new(SpecRepository::new(db)),
                todo_service,
            )),
            workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
            shared_mcp_service: Arc::new(SharedMcpService::new(&app_paths)),
            launch_profile_service: Arc::new(
                LaunchProfileService::new_with_external_skill_registry(
                    app_paths.launch_profiles_path(),
                    external_skill_registry,
                ),
            ),
            ssh_credential_service: Arc::new(SshCredentialService::new_memory()),
            cli_registry,
            daemon_manifest,
            app_instance_id: None,
        }
    }

    fn web_access_with_password(
        allow_lan: bool,
    ) -> cc_panes_core::models::settings::WebAccessSettings {
        let mut settings = cc_panes_core::models::settings::WebAccessSettings {
            allow_lan,
            auth_enabled: true,
            ..Default::default()
        };
        settings
            .set_password("test-password")
            .expect("set password");
        settings
    }

    #[test]
    fn resolve_bind_host_defaults_follow_settings() {
        let no_auth = cc_panes_core::models::settings::WebAccessSettings::default();
        assert_eq!(
            resolve_bind_host(None, &no_auth).expect("resolve"),
            "127.0.0.1"
        );
        assert_eq!(
            resolve_bind_host(None, &web_access_with_password(true)).expect("resolve"),
            "0.0.0.0"
        );
    }

    #[test]
    fn resolve_bind_host_allows_explicit_loopback_without_auth() {
        let no_auth = cc_panes_core::models::settings::WebAccessSettings::default();
        assert_eq!(
            resolve_bind_host(Some("127.0.0.1".to_string()), &no_auth).expect("resolve"),
            "127.0.0.1"
        );
    }

    #[test]
    fn resolve_bind_host_rejects_explicit_non_loopback_without_auth() {
        let no_auth = cc_panes_core::models::settings::WebAccessSettings::default();
        let error = resolve_bind_host(Some("0.0.0.0".to_string()), &no_auth)
            .expect_err("must refuse non-loopback bind without password");
        assert!(error.to_string().contains("web password is not configured"));
    }

    #[test]
    fn resolve_bind_host_explicit_non_loopback_matches_default_for_allow_devices() {
        let devices = cc_panes_core::models::settings::WebAccessSettings {
            allow_devices: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_bind_host(None, &devices).expect("resolve"),
            "0.0.0.0"
        );
        assert_eq!(
            resolve_bind_host(Some("0.0.0.0".to_string()), &devices).expect("resolve"),
            "0.0.0.0"
        );
    }

    #[test]
    fn resolve_bind_host_allows_explicit_non_loopback_with_auth() {
        assert_eq!(
            resolve_bind_host(
                Some("0.0.0.0".to_string()),
                &web_access_with_password(false)
            )
            .expect("resolve"),
            "0.0.0.0"
        );
    }

    #[test]
    fn explicit_data_dir_owns_config_path_even_when_missing() {
        let root = test_dir("explicit-data-dir");
        let paths = resolve_web_paths(Some(&root));
        let root_path = PathBuf::from(&root);

        assert_eq!(paths.default_data_dir, Some(root));
        assert_eq!(paths.config_path, Some(root_path.join("config.toml")));
        assert_eq!(paths.source, "cli");
    }

    fn json_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
    }

    fn spawn_daemon_probe_server() -> (SocketAddr, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let responses = [
                json_response("200 OK", r#"{"status":"ok"}"#),
                json_response(
                    "200 OK",
                    r#"{"status":"ok","version":"0.1.0","pid":7,"addr":"127.0.0.1:1","startedAt":10,"sessionCount":0}"#,
                ),
            ];
            for response in responses {
                let (mut stream, _) = listener.accept().expect("accept client");
                let mut request_bytes = Vec::new();
                let mut chunk = [0_u8; 1024];
                loop {
                    let n = stream.read(&mut chunk).expect("read request");
                    if n == 0 {
                        break;
                    }
                    request_bytes.extend_from_slice(&chunk[..n]);
                    if request_bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                        break;
                    }
                }
                tx.send(String::from_utf8(request_bytes).expect("request utf8"))
                    .ok();
                stream
                    .write_all(response.as_bytes())
                    .expect("write response");
            }
        });
        (addr, rx)
    }

    #[test]
    fn default_backend_uses_in_process_output_emitter() {
        let state = create_terminal_backend(
            test_backend_config("in-process", None),
            Arc::new(WsEmitter::new()),
        )
        .expect("backend state");

        assert_eq!(state.output_mode, TerminalOutputMode::Emitter);
        assert!(state.owns_sessions);
    }

    #[test]
    fn daemon_manifest_backend_uses_polling_output_and_probes_daemon() {
        let (addr, rx) = spawn_daemon_probe_server();
        let runtime_dir = test_dir("daemon");
        let manifest_path = std::path::Path::new(&runtime_dir).join("daemon-manifest.json");
        std::fs::write(
            &manifest_path,
            format!(r#"{{"addr":"{addr}","token":"secret","pid":42,"startedAt":100}}"#),
        )
        .expect("write manifest");

        let state = create_terminal_backend(
            test_backend_config(
                "daemon-paths",
                Some(manifest_path.to_string_lossy().to_string()),
            ),
            Arc::new(WsEmitter::new()),
        )
        .expect("backend state");

        assert_eq!(state.output_mode, TerminalOutputMode::Polling);
        assert!(!state.owns_sessions);
        let health = rx.recv().expect("health request");
        assert!(health.starts_with("GET /api/health HTTP/1.1"));
        assert!(!health.contains("Authorization: Bearer"));
        let status = rx.recv().expect("status request");
        assert!(status.starts_with("GET /api/daemon/status HTTP/1.1"));
        assert!(status.contains("Authorization: Bearer secret"));
        // 未随桌面启动：用本进程自己的身份。
        assert!(status.contains(&format!(
            "X-CC-Panes-Instance: {}",
            cc_panes_core::services::app_instance_id()
        )));
    }

    /// 回归：桌面随附的 web 服务必须以桌面的租约身份访问 daemon，
    /// 否则 iPad/浏览器的写入与本进程认领的会话会让单实例用户「自己抢自己」。
    #[test]
    fn companion_backend_uses_desktop_lease_identity() {
        let (addr, rx) = spawn_daemon_probe_server();
        let runtime_dir = test_dir("daemon-companion");
        let manifest_path = std::path::Path::new(&runtime_dir).join("daemon-manifest.json");
        std::fs::write(
            &manifest_path,
            format!(r#"{{"addr":"{addr}","token":"secret","pid":42,"startedAt":100}}"#),
        )
        .expect("write manifest");
        let mut config = test_backend_config(
            "daemon-companion-paths",
            Some(manifest_path.to_string_lossy().to_string()),
        );
        config.app_instance_id = Some("app-desktop-1".to_string());

        create_terminal_backend(config, Arc::new(WsEmitter::new())).expect("backend state");

        let _health = rx.recv().expect("health request");
        let status = rx.recv().expect("status request");
        assert!(status.contains("X-CC-Panes-Instance: app-desktop-1"));
    }
}
