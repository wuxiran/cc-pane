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
use crate::services::terminal_backend_state::CreatedTerminalSession;
use crate::utils::AppResult;

/// 启动管线读写的共享服务。`Clone` 只克隆 `Arc`；`tasks` 与调用方共享同一张表。
#[derive(Clone)]
pub(super) struct LaunchCtx {
    pub(super) project_service: Arc<ProjectService>,
    pub(super) workspace_service: Arc<WorkspaceService>,
    pub(super) launch_history_service: Arc<LaunchHistoryService>,
    pub(super) launch_profile_service: Arc<LaunchProfileService>,
    pub(super) settings_service: Arc<SettingsService>,
    pub(super) ssh_machine_service: Arc<SshMachineService>,
    pub(super) session_restore_service: Arc<SessionRestoreService>,
    pub(super) task_binding_service: Arc<crate::services::TaskBindingService>,
    pub(super) history_watch_manager: Arc<cc_panes_core::services::HistoryWatchManager>,
    /// cliTool 准入白名单的数据源（adapter 声明的 `supports_orchestrated_launch`）。
    pub(super) cli_registry: Arc<CliToolRegistry>,
    /// `get_task_status(taskId)` / `/api/task-status` 的数据源。
    pub(super) tasks: Arc<Mutex<HashMap<String, TaskStatus>>>,
}

/// Codex launch-history 后台回填（不等待结果）。
pub(super) trait LaunchHistoryBackfill: Send + Sync {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    );
}

/// 建会话后端。
pub(super) trait LaunchSessionBackend: LaunchHistoryBackfill {
    /// 当前终端后端：取消、paste-ready、提交、kill、父会话反查都走它。每次现取
    /// （daemon 掉线重连后会换成新后端）。
    fn backend(&self) -> Arc<dyn TerminalBackend>;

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
pub(super) trait LaunchEnvironment: LaunchSessionBackend {
    /// 通知前端为新会话建标签（`orchestrator-launch-task`）。管线忽略失败。
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String>;

    /// 管线走到某个彼此没有可观测副作用、但顺序受约束的步骤时调用（`replay_account`、
    /// `resolve_context`、`attach_dispatch_binding`、`log_session_created`）。默认什么都不做。
    fn observe_step(&self, _step: &'static str) {}
}

/// 在阻塞线程上调 `TerminalBackend`；`backend` 由调用方先取好。
pub(super) async fn blocking_backend_call<T, F>(
    backend: Arc<dyn TerminalBackend>,
    operation: F,
) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn TerminalBackend>) -> cc_panes_core::utils::AppResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || operation(backend))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}
