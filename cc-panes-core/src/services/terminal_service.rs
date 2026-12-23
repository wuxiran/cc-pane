use crate::constants::events as EV;
use crate::events::{EventEmitter, SessionNotifier, TurnSignal};
use crate::models::shared_mcp::SharedMcpConfig;
use crate::models::{
    CliTool, CreateSessionRequest, JobMemoryWarning, LaunchProfile, LaunchProfileMcpMode,
    LaunchProfileSkillMode, LaunchProviderSelection, McpDelivery, PolicyOutcome,
    ResourcePolicyStatus, SessionResourcePolicy, SshConnectionInfo, StoreCheckpointOutcome,
    TerminalBufferMode, TerminalCheckpoint, TerminalDeltaResize, TerminalExit, TerminalGeometry,
    TerminalOutputFlowStat, TerminalRecoverySnapshot, TerminalReplaySnapshot, WslLaunchInfo,
};
use crate::pty::{spawn_pty, PtyConfig, PtyProcess, ReaderIoWatch};
use crate::services::pi_rpc_service::PiManagedStateCleanup;
use crate::services::{
    adapt_plan_for_runtime, managed_provider_conflict_env_keys, resolve_provider_plan,
    validate_provider_runtime, CreateSessionOutcome, DefaultSkillService, LaunchProfileService,
    PiRpcLaunchSpec, ProjectCliHooksService, ProviderLaunchEnv, ProviderMode,
    ProviderResolutionInput, ProviderService, ResolvedProviderPlan, SettingsService, SpecService,
    SshConnectionService, SshCredentialService, TerminalLinkContext, WorkspaceService,
};
use crate::utils::error::{AppError, AppResult};
use crate::utils::{orchestrator_manifest, validate_launch_cwd, AppPaths, LaunchRuntime};
use anyhow::{anyhow, Result};
use cc_cli_adapters::launch_args::{self, LaunchArgsInput, LaunchOption};
use cc_cli_adapters::{
    CliAdapterContext, CliProvider, CliToolAdapter, CliToolRegistry, PiAdapterOptions, PiTransport,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
#[cfg(test)]
use std::thread;
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

mod create_session;
mod exit_hook;
mod exit_waiter;
mod extra_mcp;
mod input;
mod launch_command;
mod launch_lifecycle;
mod launch_options;
mod launch_resolve;
mod osc_progress;
mod output;
mod output_batcher;
mod output_decode;
mod output_observer;
mod output_reader;
mod output_sink;
mod pi_rpc_launch;
mod replay;
mod resource_policy;
mod session_env;
mod session_start;
mod session_tables;
mod shells;
mod signal_observers;
mod ssh_auth_observer;
mod ssh_launch;
mod status;
mod status_inference;
mod status_observer;
mod termination;

// 子模块之间经由这里互相引用。
use extra_mcp::*;
use input::*;
use launch_command::*;
use launch_lifecycle::*;
use launch_options::*;
use launch_resolve::*;
use osc_progress::*;
use output_decode::*;
use replay::*;
use session_env::*;
use session_start::*;
use session_tables::*;
use shells::*;
use ssh_launch::*;
use status::*;
use status_inference::*;

// 对外接口。
pub use input::wrap_bracketed_paste;
pub use osc_progress::{OscProgressBadge, OscProgressState};
pub(crate) use replay::should_suppress_cold_replay;
pub use replay::SessionOutput;
pub use shells::{detect_shells, ShellInfo};
pub use status::{HeavyQueueStatus, KillReason, SessionStatus, SessionStatusInfo, StatusSource};

mod agent_chat_launch;
pub use agent_chat_launch::{codex_config_overrides_to_json, AgentChatLaunchOverlay};
mod csi_mode_detect;
mod cursor_chat_capture;
mod freehand_session_capture;
mod hooks_sync;
mod launch_threads;
mod osc_resume_capture;
mod osc_state_detect;
mod output_archive;
mod output_batch_clock;
mod plain_output;
mod redact_gateway_launch;
mod resume_capture;
#[cfg(test)]
mod runtime_regression_tests;
#[cfg(test)]
mod test_session_tests;
use plain_output::OutputBuffer;
mod shell_integration;
mod which_cache;
#[cfg(windows)]
mod windows_codex;
mod wsl_codex;
#[cfg(test)]
pub(crate) use wsl_codex::native_cli_install_hint;
mod wsl_mcp_proxy;
#[cfg(any(windows, test))]
mod wsl_opencode;

use self::which_cache::cached_which;
use self::wsl_codex::{strip_wsl_proxy_env_vars, WslManagedPiStateCleanup, WSL_PROXY_ENV_KEYS};
use super::ssh_terminal_service::{spawn_ssh_terminal, SshTerminalConfig};
use super::terminal_output_flow::{
    OutputFlowDiagnostics, OutputFlowGate, ParkOutcome, FAILSAFE_TIMEOUTS_BEFORE_DESYNC,
    PRODUCER_PAUSE_FAILSAFE,
};

/// 供会话历史在恢复 Codex 前复用现有 rollout 预检，不改变捕获链行为。
pub fn codex_rollout_exists(session_id: &str, distro: Option<&str>) -> Option<bool> {
    osc_resume_capture::codex_rollout_exists(session_id, distro)
}

/// 同上，本地检查时把各登录账号的 `CODEX_HOME` 也算进去。
pub fn codex_rollout_exists_in(
    session_id: &str,
    distro: Option<&str>,
    extra_codex_homes: &[PathBuf],
) -> Option<bool> {
    osc_resume_capture::codex_rollout_exists_in(session_id, distro, extra_codex_homes)
}

// ============ 输出缓冲区 ============

/// 会话的宿主半边：进程、写入通道与输出流状态（纯 PTY / 字节流层面，不含业务字段）。
///
/// 存在 `TerminalService.sessions`；与之配对的业务字段在 [`SessionMeta`]
/// （`TerminalService.session_meta`）。两张表只经由 `SessionTablesGuard` 成对增删。
/// A quiet read alone is normal. Only unanswered input permits one recovery probe.
struct HostSession {
    process: Arc<dyn PtyProcess>,
    writer_tx: mpsc::SyncSender<WriterCommand>,
    exit_code: Arc<Mutex<Option<i32>>>,
    last_output_at: Arc<Mutex<Instant>>,
    /// reader 线程取消标志：kill() 设置为 true，reader 线程检查后退出
    cancelled: Arc<AtomicBool>,
    /// 输出缓冲区（ANSI 已剥离的纯文本行）
    output_buffer: Arc<Mutex<OutputBuffer>>,
    /// attach-existing 时重建屏幕用的原始 VT 缓冲
    replay_buffer: Arc<Mutex<ReplayBuffer>>,
    /// 投递记账（B-5）：已 emit 但前端未确认的字节数，Stage 3 的暂停水位输入。
    output_flow: Arc<OutputFlowGate>,
    /// reader 心跳：把「卡在 read()」和 gate park 分开。
    reader_watch: Arc<ReaderIoWatch>,
}

/// 会话的业务半边：启动来源、CLI、状态与托管状态清理。
///
/// `paste_ready` 由读线程 observer 写、退出 / kill 路径清零、输入路径读——
/// 三方共享同一个 `Arc`，这里只是它在会话表里的落脚处，并不复制状态。
struct SessionMeta {
    launch_id: Option<String>,
    project_path: String,
    runtime_kind: String,
    /// WSL 发行版（runtime_kind == "wsl" 时有值），随状态上报给资源管理器。
    wsl_distro: Option<String>,
    /// 这条会话跑的是哪个 CLI。submit 时据此判断目标是不是带 composer 的 TUI——
    /// 纯 shell 与 TUI agent 对「多行文本里的换行」期待相反。
    cli_tool: CliTool,
    status: Arc<Mutex<SessionStatus>>,
    /// Daemon sessions receive hook statuses over HTTP without owning the app's
    /// state machine. Keep the same 30s authority window in the PTY process.
    hook_updated_at: Arc<Mutex<Option<Instant>>>,
    /// TUI 已通过 DECSET 2004 宣告可接收 bracketed paste。
    paste_ready: Arc<AtomicBool>,
    /// Managed Pi launches own an isolated adapter state directory. Native Pi
    /// has no descriptor and therefore never reaches this cleanup path.
    managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
    /// WSL managed Pi state lives under the distribution user's home, so it
    /// needs its own cleanup descriptor instead of the local adapter root.
    managed_wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup>,
}

/// Orchestrator 连接信息（port + token），启动后注入
#[derive(Debug, Clone)]
pub struct OrchestratorInfo {
    pub port: u16,
    pub token: String,
}

/// 探测 loopback 端口上是否为**我们自己的** orchestrator。
///
/// 仅做裸 TCP connect 不够：orchestrator 端口是 OS 随机分配的，宿主退出后可能被
/// 无关本地进程回收；裸 connect 会误判可达，进而把真实 token 注入陌生进程。
/// 这里改为对 `/api/health` 发一个最小 HTTP 请求，校验返回体是本 orchestrator 独有的
/// `{"status":"ok"}`——陌生监听者不会实现该路由与该载荷，从而杜绝 token 外泄。
pub fn local_orchestrator_endpoint_reachable(port: u16, data_dir: &std::path::Path) -> bool {
    use std::io::{Read, Write};

    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(250))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));

    let request =
        "GET /api/health HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".as_bytes();
    if stream.write_all(request).is_err() {
        return false;
    }

    let mut response = Vec::with_capacity(256);
    let mut buf = [0_u8; 256];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                response.extend_from_slice(&buf[..n]);
                if response.len() > 4096 {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let text = String::from_utf8_lossy(&response);
    let manifest =
        std::fs::read_to_string(data_dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE))
            .ok()
            .filter(|content| {
                orchestrator_manifest::parse_endpoint(content).is_some_and(|(p, _)| p == port)
            })
            .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok());
    orchestrator_manifest::health_matches_manifest(&text, manifest.as_ref())
}

/// A session's exit code, filled by its wait thread when the process is reaped.
type ExitCodeSlot = Arc<Mutex<Option<i32>>>;

/// 终端服务 - 管理多个 PTY 会话
///
/// # 会话表与锁顺序
///
/// 一个会话拆在两张表里：`sessions`（[`HostSession`]，宿主）与 `session_meta`
/// （[`SessionMeta`]，业务）。全局锁顺序固定为：
///
/// ```text
/// active_launches / cancelled_launches  →  sessions（host） →  session_meta
///     → 会话内部的 Arc<Mutex<..>>、dead_buffers、input_mutexes、state_machine、旁路存储
/// ```
///
/// 规则：
/// - 只能按上面的方向嵌套，**绝不反向**：持有 `session_meta` 时不得再拿 `sessions`；
///   持有任一会话表时不得再拿 `active_launches` / `cancelled_launches`。
///   `active_launches` 与 `cancelled_launches` 彼此从不嵌套。
/// - 增删永远成对：经 `lock_session_tables*` 先拿 host 再拿 meta，在同一临界区里
///   同时插入 / 移除两边。因此在任一表锁之外观察，两张表的 key 集合恒相同——
///   只看一张表的读者（只要宿主字段或只要业务字段）与拆分前看到的会话集合一致。
/// - 同时需要两边字段的读者也走 `lock_session_tables*`（同样 host → meta），
///   拿到的是与拆分前相同的原子快照；只需要一边的读者只拿那一张表。
/// - `insert_launched_session` 在持有 `cancelled_launches` 时登记两张表；
///   `cancel_launch` 在持有 `cancelled_launches` 时只查 `session_meta`（launch_id）。
///   两者共用 `cancelled_launches` 这把外层锁，取消与登记的原子性不变。
/// - 读线程 observer 与退出钩子不得拿任何会话表锁；唯一例外是退出时的
///   `SessionRetireHook`（拆分前就拿 `sessions`），它同样按 host → meta 成对移除。
pub struct TerminalService {
    /// 宿主半边。锁顺序见类型文档。
    sessions: Arc<Mutex<HashMap<String, HostSession>>>,
    /// 业务半边，与 `sessions` 同 key、成对增删。只能在 `sessions` 之后（或单独）上锁。
    session_meta: Arc<Mutex<HashMap<String, SessionMeta>>>,
    /// Launch ids currently being created. This closes duplicate/retry races before a session id
    /// exists, while the session map remains the source of truth after registration.
    active_launches: Mutex<HashSet<String>>,
    /// One-shot launch ids cancelled by an outer deadline before a session id was available.
    cancelled_launches: Mutex<HashMap<String, Instant>>,
    /// 已退出会话的缓冲区，保留 5 分钟供事后读取
    dead_buffers: Arc<Mutex<HashMap<String, DeadBufferEntry>>>,
    /// resume 失败退出的会话：输出不落盘成冷重放用的 `.output`（见
    /// `should_suppress_cold_replay`）。与 dead_buffers 同口径 5 分钟过期。
    cold_replay_suppressed: Arc<Mutex<HashMap<String, Instant>>>,
    settings_service: Arc<SettingsService>,
    provider_service: Arc<ProviderService>,
    notifier: parking_lot::RwLock<Option<Arc<dyn SessionNotifier>>>,
    emitter: parking_lot::RwLock<Option<Arc<dyn EventEmitter>>>,
    app_paths: Arc<AppPaths>,
    /// Orchestrator 连接信息，setup 阶段设置
    orchestrator_info: Mutex<Option<OrchestratorInfo>>,
    /// hook 驱动的会话状态机（阶段 2.8 setter 注入；用于 ANSI 推断降级判定）
    state_machine: Arc<Mutex<Option<Arc<crate::services::SessionStateMachine>>>>,
    /// Spec 服务（终端启动时自动注入 active spec prompt）
    spec_service: Mutex<Option<Arc<SpecService>>>,
    /// CLI 工具适配器注册表
    cli_registry: Arc<CliToolRegistry>,
    /// 项目级 CLI hooks 服务
    project_cli_hooks_service: Arc<ProjectCliHooksService>,
    ssh_credential_service: Arc<SshCredentialService>,
    ssh_connection_service: Arc<SshConnectionService>,
    /// 共享 MCP 服务引用（setup 阶段注入）
    shared_mcp_service: parking_lot::RwLock<Option<Arc<crate::services::SharedMcpService>>>,
    /// daemon 模式下由 control 通道推送的共享 MCP running URL 表。
    /// None = 从未收到推送（旧 app / 尚未连接）；Some(空 map) = 明确告知当前没有 running server。
    /// in-process 模式恒为 None，走 shared_mcp_service.get_running_servers_urls() 原路径。
    shared_mcp_url_override: parking_lot::RwLock<Option<HashMap<String, String>>>,
    /// Tauri 打包资源目录。Linux 安装布局下它不一定与主程序同目录。
    sidecar_resource_dir: parking_lot::RwLock<Option<PathBuf>>,
    launch_profile_service: parking_lot::RwLock<Option<Arc<LaunchProfileService>>>,
    workspace_service: parking_lot::RwLock<Option<Arc<WorkspaceService>>>,
    /// 每个 session 独立串行化所有输入写入，避免键盘输入、粘贴和 submit 互相交错。
    // Arc 以便自然退出的 wait 线程也能清理条目（kill 走 &self，wait 走 move 闭包）
    input_mutexes: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// OSC 9;4 进度徽章旁路存储（F5）。**独立于 `SessionStateEntry`**：往状态机
    /// 条目里塞 progress 会污染 `last_hook_event_at`（被 `seconds_since_last_hook`
    /// 用作 hook 活跃判定），给无 hook 的 OSC-only CLI 误关 ANSI 推断降级。
    /// 生命周期：read 线程写入、build_session_status_info 读取（含 TTL 衰减）、
    /// 会话结束（wait 线程 / kill）清条目。
    osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    /// 会话资源策略下发结果（spawn 时从 `PtySpawnResult` 带回，`set_resource_policy` 更新），
    /// 由 `build_session_status_info` 注入状态；生命周期同 `osc_progress_store`。
    resource_policy_store: Arc<parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    /// Job 内存通知越线（W5）：完成端口监听线程写入、`clear_job_memory_warning` 清除并
    /// 重新武装水位；生命周期同上两个旁路存储。
    job_memory_warning_store: Arc<parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    /// 当前状态的来源（hook / 画面强判据 / 画面弱判据），见 `status::StatusSource`。
    /// 生命周期同上几个旁路存储。
    status_source_store: status::StatusSourceStore,
}

/// Job 越线回调推状态时需要的会话上下文；spawn 之后才齐，故用 OnceLock 延迟填充。
/// 回调在上下文就位前触发（理论上只有微秒级窗口）就只落存储不推事件，由下一次
/// 常规状态发射自然带出。
struct JobMemoryEmitContext {
    status: Arc<Mutex<SessionStatus>>,
    pid: u32,
    runtime_kind: String,
    wsl_distro: Option<String>,
}

/// PTY reader → 合批线程的有界通道容量（B-1）。与 WS 层对齐
/// （`ws_emitter.rs` SESSION_CHANNEL_CAPACITY = 256）。生产者暂停是主机制，
/// 这里只在闸门被关掉 / 对端无回执能力 / 洪流快过闸门时兜底。
const OUTPUT_BATCH_CHANNEL_CAPACITY: usize = 256;

/// 会话数据目录环境变量：hook（`cc-panes-paths::DataDirResolver` 的第一优先级）与
/// cc-panes-ctl 都读它。不下发时 hook 只能按构建类型猜 `~/.cc-panes[-dev]`，用户在设置里
/// 自定义了数据目录（`CCPANES_CONFIG_DIR`）就对不上。
pub(crate) const SESSION_DATA_DIR_ENV_KEY: &str = "CC_PANES_DATA_DIR";

/// WSLENV 条目：`/p` 让 WSL 把 Windows 路径翻成 `/mnt/...` 形式。
const SESSION_DATA_DIR_WSLENV_ENTRY: &str = "CC_PANES_DATA_DIR/p";

/// 把当前实例实际使用的数据目录下发给会话。
///
/// - SSH：远端看不到本机目录，不下发（与 `CC_PANES_PLANS_DIR` 同口径）。
/// - WSL：同时写进 WSLENV（带 `/p`）。合并逻辑与 `wsl_codex::forward_wsl_env_vars`
///   一致：保留既有条目、同键去重、追加。create_session 后面那段统一的 WSLENV 拼接
///   会把这里已有的 WSLENV 当 `existing` 前缀保留。
pub(crate) fn apply_session_data_dir_env(
    env_vars: &mut HashMap<String, String>,
    data_dir: &Path,
    runtime: crate::utils::PerfEnvRuntime,
) {
    use crate::utils::PerfEnvRuntime;
    if runtime == PerfEnvRuntime::Ssh {
        return;
    }
    env_vars.insert(
        SESSION_DATA_DIR_ENV_KEY.to_string(),
        data_dir.to_string_lossy().into_owned(),
    );
    if runtime != PerfEnvRuntime::Wsl {
        return;
    }
    let mut entries = env_vars
        .get("WSLENV")
        .map(|value| {
            value
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    entries.retain(|entry| entry.split('/').next() != Some(SESSION_DATA_DIR_ENV_KEY));
    entries.push(SESSION_DATA_DIR_WSLENV_ENTRY.to_string());
    env_vars.insert("WSLENV".to_string(), entries.join(":"));
}

impl TerminalService {
    pub fn new(
        settings_service: Arc<SettingsService>,
        provider_service: Arc<ProviderService>,
        app_paths: Arc<AppPaths>,
        cli_registry: Arc<CliToolRegistry>,
        project_cli_hooks_service: Arc<ProjectCliHooksService>,
        ssh_credential_service: Arc<SshCredentialService>,
    ) -> Self {
        let ssh_connection_service = Arc::new(SshConnectionService::new(
            ssh_credential_service.clone(),
            app_paths.data_dir().join("ssh-known-hosts"),
        ));
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            session_meta: Arc::new(Mutex::new(HashMap::new())),
            active_launches: Mutex::new(HashSet::new()),
            cancelled_launches: Mutex::new(HashMap::new()),
            dead_buffers: Arc::new(Mutex::new(HashMap::new())),
            cold_replay_suppressed: Arc::new(Mutex::new(HashMap::new())),
            settings_service,
            provider_service,
            notifier: parking_lot::RwLock::new(None),
            emitter: parking_lot::RwLock::new(None),
            app_paths,
            orchestrator_info: Mutex::new(None),
            state_machine: Arc::new(Mutex::new(None)),
            spec_service: Mutex::new(None),
            cli_registry,
            project_cli_hooks_service,
            ssh_credential_service,
            ssh_connection_service,
            shared_mcp_service: parking_lot::RwLock::new(None),
            shared_mcp_url_override: parking_lot::RwLock::new(None),
            sidecar_resource_dir: parking_lot::RwLock::new(None),
            launch_profile_service: parking_lot::RwLock::new(None),
            workspace_service: parking_lot::RwLock::new(None),
            input_mutexes: Arc::new(Mutex::new(HashMap::new())),
            osc_progress_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            resource_policy_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            job_memory_warning_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            status_source_store: Arc::new(parking_lot::RwLock::new(HashMap::new())),
        }
    }

    pub fn ssh_connection_service(&self) -> Arc<SshConnectionService> {
        self.ssh_connection_service.clone()
    }

    /// Set event emitter (called during setup when AppHandle is available)
    pub fn set_emitter(&self, emitter: Arc<dyn EventEmitter>) {
        *self.emitter.write() = Some(emitter);
    }

    /// Set session notifier (called during setup when AppHandle is available)
    pub fn set_notifier(&self, notifier: Arc<dyn SessionNotifier>) {
        *self.notifier.write() = Some(notifier);
    }

    /// 设置 Spec 服务（用于终端启动时自动注入 active spec prompt）
    pub fn set_spec_service(&self, spec_service: Arc<SpecService>) {
        if let Ok(mut svc) = self.spec_service.lock() {
            *svc = Some(spec_service);
        }
    }

    /// 设置共享 MCP 服务引用（setup 阶段调用）
    pub fn set_shared_mcp_service(&self, service: Arc<crate::services::SharedMcpService>) {
        *self.shared_mcp_service.write() = Some(service);
        info!("[terminal] SharedMcpService injected");
    }

    /// 设置 daemon control 通道推送的共享 MCP running URL 覆盖表。
    /// `None` 表示清除推送状态并回落到本进程 SharedMcpService 的运行时状态。
    pub fn set_shared_mcp_url_override(&self, urls: Option<HashMap<String, String>>) {
        let description = match urls.as_ref() {
            Some(urls) => format!("{} running server(s)", urls.len()),
            None => "no override".to_string(),
        };
        *self.shared_mcp_url_override.write() = urls;
        info!("[terminal] Shared MCP URL override updated: {description}");
    }

    #[cfg(test)]
    pub(crate) fn shared_mcp_url_override_for_test(&self) -> Option<HashMap<String, String>> {
        self.shared_mcp_url_override.read().clone()
    }

    pub fn set_sidecar_resource_dir(&self, resource_dir: PathBuf) {
        *self.sidecar_resource_dir.write() = Some(resource_dir);
    }

    /// 本服务的资源目录；daemon 进程里没人调 `set_sidecar_resource_dir`，退回 app 经创建
    /// 请求带过来的进程级值（`sidecar_resource::process_resource_dir`）。
    fn effective_sidecar_resource_dir(&self) -> Option<PathBuf> {
        self.sidecar_resource_dir
            .read()
            .clone()
            .or_else(super::sidecar_resource::process_resource_dir)
    }

    pub fn set_launch_profile_service(&self, service: Arc<LaunchProfileService>) {
        *self.launch_profile_service.write() = Some(service);
        info!("[terminal] LaunchProfileService injected");
    }

    pub fn set_workspace_service(&self, service: Arc<WorkspaceService>) {
        *self.workspace_service.write() = Some(service);
        info!("[terminal] WorkspaceService injected");
    }

    /// 本服务解析启动环境变量时用的供应商密钥存储（daemon 用它接收主程序推来的值）。
    pub fn provider_secret_store(&self) -> Arc<crate::services::ProviderSecretStore> {
        self.provider_service.secret_store().clone()
    }

    pub fn terminal_link_context(
        &self,
        session_id: &str,
    ) -> AppResult<Option<TerminalLinkContext>> {
        // 全是业务字段：只拿 session_meta。
        let session_meta = self
            .session_meta
            .lock()
            .map_err(|_| AppError::from("sessions lock poisoned"))?;
        let Some(session) = session_meta.get(session_id) else {
            return Ok(None);
        };
        let status = session
            .status
            .lock()
            .map_err(|_| AppError::from("session status lock poisoned"))?;
        if status.is_terminal() {
            return Ok(None);
        }
        Ok(Some(TerminalLinkContext {
            project_path: session.project_path.clone(),
            runtime_kind: session.runtime_kind.clone(),
        }))
    }

    /// 返回所有活跃（非 Exited）session 的根 PID
    pub fn get_active_pids(&self) -> Vec<u32> {
        let tables = match self.lock_session_tables() {
            Ok(tables) => tables,
            Err(_) => return Vec::new(),
        };
        tables
            .iter()
            .filter_map(|(_, host, meta)| {
                let status = *meta.status.lock().unwrap_or_else(|e| e.into_inner());
                if status != SessionStatus::Exited {
                    Some(host.process.pid())
                } else {
                    None
                }
            })
            .collect()
    }

    /// 调整终端大小
    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<()> {
        let process = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            Arc::clone(
                &sessions
                    .get(session_id)
                    .ok_or_else(|| anyhow!("Session not found: {}", session_id))?
                    .process,
            )
        };
        // A ConPTY resize/recovery may wait. It must not hold every session's lock.
        process.resize(cols, rows)?;
        if let Some(session) = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
        {
            session
                .output_buffer
                .lock()
                .map_err(|_| anyhow!("output buffer lock poisoned"))?
                .resize(cols, rows);
            session
                .replay_buffer
                .lock()
                .map_err(|_| anyhow!("replay_buffer lock poisoned"))?
                .record_geometry(cols, rows);
            session.output_flow.note_geometry(cols, rows);
        }
        Ok(())
    }

    pub fn get_available_shells(&self) -> Vec<ShellInfo> {
        detect_shells()
    }

    /// POSIX shell 安全转义：单引号包裹，内部单引号用 '\'' 处理
    fn shell_escape(s: &str) -> String {
        cc_panes_paths::posix_quote(s)
    }

    /// 检查环境变量 key 是否符合 `^[A-Z_][A-Z0-9_]*$` 格式（白名单）
    fn is_valid_env_key(key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        let mut chars = key.chars();
        // 首字符必须是 A-Z 或 _
        match chars.next() {
            Some(c) if c.is_ascii_uppercase() || c == '_' => {}
            _ => return false,
        }
        // 后续字符必须是 A-Z, 0-9 或 _
        chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    }

    /// 获取 CLI 工具注册表
    pub fn cli_registry(&self) -> &Arc<CliToolRegistry> {
        &self.cli_registry
    }

    /// 设置 Orchestrator 连接信息（setup 阶段调用）
    pub fn set_orchestrator_info(&self, port: u16, token: String) {
        if let Ok(mut info) = self.orchestrator_info.lock() {
            *info = Some(OrchestratorInfo { port, token });
            info!("[terminal] Orchestrator info set: port={}", port);
        }
    }

    fn healthy_orchestrator_info(&self) -> Option<OrchestratorInfo> {
        let manifest_info = orchestrator_manifest::read_active_endpoint(self.app_paths.data_dir())
            .map(|(port, token)| OrchestratorInfo { port, token });
        let cached_info = self.orchestrator_info.lock().ok().and_then(|g| g.clone());
        let mut candidates = Vec::with_capacity(2);
        if let Some(info) = manifest_info {
            candidates.push(("manifest", info));
        }
        if let Some(info) = cached_info {
            let duplicate = candidates
                .iter()
                .any(|(_, existing)| existing.port == info.port && existing.token == info.token);
            if !duplicate {
                candidates.push(("cache", info));
            }
        }

        for (source, info) in candidates {
            if local_orchestrator_endpoint_reachable(info.port, self.app_paths.data_dir()) {
                if let Ok(mut guard) = self.orchestrator_info.lock() {
                    *guard = Some(info.clone());
                }
                info!(
                    source,
                    port = info.port,
                    "orchestrator endpoint is reachable; using ccpanes MCP injection"
                );
                return Some(info);
            }
            warn!(
                source,
                port = info.port,
                "orchestrator endpoint is not reachable; trying next ccpanes MCP candidate"
            );
        }

        if let Ok(mut guard) = self.orchestrator_info.lock() {
            *guard = None;
        }
        warn!("no reachable orchestrator endpoint; skipping ccpanes MCP injection");
        None
    }

    /// 注入 SessionStateMachine 引用（setup 阶段调用）。
    ///
    /// 阶段 2.8：用于 ANSI 推断降级判定 —— hook 在 30s 内有上报时，
    /// PTY 输出 ANSI 推断不再覆盖状态机维护的细分 status（Thinking/ToolRunning 等）。
    pub fn set_state_machine(&self, sm: Arc<crate::services::SessionStateMachine>) {
        if let Ok(mut guard) = self.state_machine.lock() {
            *guard = Some(sm);
            info!("[terminal] SessionStateMachine reference injected");
        }
    }

    /// Only the ending term may detach its machine. A later term may have replaced it.
    pub fn detach_state_machine(&self, sm: &Arc<crate::services::SessionStateMachine>) {
        if let Ok(mut current) = self.state_machine.lock() {
            if current
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, sm))
            {
                *current = None;
            }
        }
    }

    pub fn desktop_mcp_urls(&self) -> Option<HashMap<String, String>> {
        self.shared_mcp_url_override.read().clone()
    }
}

/// 获取 Windows Build Number（用于 xterm.js windowsPty 配置）
#[cfg(windows)]
pub fn get_windows_build_number() -> u32 {
    use std::mem::{self, MaybeUninit};
    use windows::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
    unsafe {
        let mut info: OSVERSIONINFOW = MaybeUninit::zeroed().assume_init();
        info.dwOSVersionInfoSize = mem::size_of::<OSVERSIONINFOW>() as u32;
        let _ = GetVersionExW(&mut info);
        info.dwBuildNumber
    }
}

#[cfg(not(windows))]
pub fn get_windows_build_number() -> u32 {
    0
}

#[cfg(test)]
#[path = "terminal_service_tests.rs"]
mod tests;
