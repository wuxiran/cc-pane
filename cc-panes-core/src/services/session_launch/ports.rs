//! 启动管线的端口与窄上下文（docs/121 3.3，docs/123 §6.1）。
//!
//! 管线（`LaunchService`、运行时 / prompt 解析、建会话的 deadline 与回收、history / `tasks`
//! 记账）只依赖这里的东西：
//! - [`LaunchCtx`]：管线读写的共享服务，全部是进程无关的 core 服务加上进程内的 `tasks` 表；
//! - [`LaunchSessionBackend`]：建会话后端。桌面实现包 `TerminalBackendState` 与
//!   `SessionCreator`：建会话走 `create_session_with_recovery`，钥匙串密钥 / SSH 密码推送、
//!   Claude 目录信任、YOLO pin、脱敏网关预检、daemon 换代复检与掉线重连都在这一个边界里；
//! - [`LaunchHistoryBackfill`]：Codex launch-history 后台回填；
//! - [`LaunchEnvironment`]：以上两者，再加上前端标签通告（`orchestrator-launch-task`）与
//!   步骤观测。
use super::*;
use crate::utils::AppResult;

/// 启动管线读写的共享服务。`Clone` 只克隆 `Arc`；`tasks` 与调用方共享同一张表。
#[derive(Clone)]
pub struct LaunchCtx {
    pub project_service: Arc<ProjectService>,
    pub workspace_service: Arc<WorkspaceService>,
    pub launch_history_service: Arc<LaunchHistoryService>,
    pub launch_profile_service: Arc<LaunchProfileService>,
    pub settings_service: Arc<SettingsService>,
    pub ssh_machine_service: Arc<SshMachineService>,
    pub session_restore_service: Arc<SessionRestoreService>,
    pub task_binding_service: Arc<crate::services::TaskBindingService>,
    pub history_watch_manager: Arc<crate::services::HistoryWatchManager>,
    /// cliTool 准入白名单的数据源（adapter 声明的 `supports_orchestrated_launch`）。
    pub cli_registry: Arc<CliToolRegistry>,
    /// `get_task_status(taskId)` / `/api/task-status` 的数据源。
    pub tasks: Arc<Mutex<HashMap<String, TaskStatus>>>,
}

/// Codex launch-history 后台回填（不等待结果）。
pub trait LaunchHistoryBackfill: Send + Sync {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    );
}

/// 建会话后端。
pub trait LaunchSessionBackend: LaunchHistoryBackfill {
    /// 当前终端后端：取消、paste-ready、提交、kill、父会话反查都走它。每次现取
    /// （daemon 掉线重连后会换成新后端）。
    fn backend(&self) -> Arc<dyn TerminalBackend>;

    /// Additional host authority for unattended queue decisions. The desktop
    /// already checks its TerminalBackend write claim. The daemon must also
    /// check its orchestration term and the control connection's session claim.
    /// The caller runs this on a blocking thread.
    fn may_authorize_unattended(
        &self,
        _session_id: &str,
        _lease: Option<&crate::repository::LeaseRepository>,
    ) -> bool {
        true
    }

    /// 决定多行 prompt 能否等终端就绪后粘贴（只有进程内后端读得到 paste-ready）。
    fn backend_kind(&self) -> TerminalBackendKind;

    /// 阻塞调用（调用方放在 `spawn_blocking` 里）。返回的 `backend` 是实际建出会话的那个，
    /// 凭证落库与超时回收都必须用它。
    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession>;
}

/// 启动管线需要的全部进程相关能力。
pub trait LaunchEnvironment: LaunchSessionBackend {
    /// 通知前端为新会话建标签（`orchestrator-launch-task`）。管线忽略失败。
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String>;

    /// 管线走到某个彼此没有可观测副作用、但顺序受约束的步骤时调用（`replay_account`、
    /// `resolve_context`、`attach_dispatch_binding`、`log_session_created`）。默认什么都不做。
    fn observe_step(&self, _step: &'static str) {}
}

/// 在阻塞线程上调 `TerminalBackend`；`backend` 由调用方先取好。
pub async fn blocking_backend_call<T, F>(
    backend: Arc<dyn TerminalBackend>,
    operation: F,
) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn TerminalBackend>) -> crate::utils::AppResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || operation(backend))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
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
    /// 适配器的非致命启动提示（见 `CreateSessionOutcome::launch_warnings`）。
    pub launch_warnings: Vec<String>,
}

/// `run_launch_history_backfill` 除 `AppHandle` / `LaunchHistoryService` 以外的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchHistoryBackfillRequest {
    pub launch_id: String,
    pub pty_session_id: String,
    pub cli_tool: String,
    pub runtime_kind: String,
    pub wsl_distro: Option<String>,
    pub project_path: String,
    pub workspace_path: Option<String>,
    pub after_ts: String,
}
