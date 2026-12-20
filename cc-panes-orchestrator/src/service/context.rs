//! 组合根与窄上下文（docs/121 2.7）：`AppState`（axum / MCP 共享状态，`start()` 组装）、
//! `backend_call*`（在阻塞线程上调 `TerminalBackend`），以及从 `AppState` 取出某一领域
//! 实际要用的那几个共享句柄的窄上下文。
//!
//! `CollabCtx` 合并了原来的 `ReportRuntime`（worker report 补投）与 `DirectiveRuntime`
//! （leader directive / 跨面板消息补投）：两者本来就取同一个 `AppState` 里的同一组 `Arc`，
//! 合并后队列、锁、缓存仍与 `AppState` 共享（见 `app_state_tests`）。
use super::*;

/// 协作（report / directive 投递与补投）所需的共享状态。`Clone` 只克隆 `Arc`。
#[derive(Clone)]
pub struct CollabCtx {
    pub terminal_backend: Arc<dyn LaunchSessionBackend>,
    pub session_state_machine: Arc<cc_panes_core::services::SessionStateMachine>,
    pub task_binding_service: Arc<cc_panes_core::services::TaskBindingService>,
    pub pipe_event_service: Arc<PipeEventService>,
    // ---- worker report 补投 ----
    pub pending_worker_reports: Arc<Mutex<PendingReportMap>>,
    pub report_delivery_locks: Arc<ReportDeliveryLocks>,
    pub sent_report_keys: Arc<Mutex<SentReportCache>>,
    pub failed_report_events: Arc<Mutex<FailedReportCache>>,
    pub dsh_service: Arc<cc_panes_core::services::DshService>,
    // ---- leader directive / 跨面板消息补投 ----
    pub pending_directives: Arc<Mutex<PendingDirectiveMap>>,
    pub directive_delivery_locks: Arc<DirectiveDeliveryLocks>,
}

impl CollabCtx {
    pub fn from_app_state(state: &AppState) -> Self {
        Self {
            terminal_backend: state.terminal_backend.clone(),
            session_state_machine: state.session_state_machine.clone(),
            task_binding_service: state.task_binding_service.clone(),
            pipe_event_service: state.pipe_event_service.clone(),
            pending_worker_reports: state.pending_worker_reports.clone(),
            report_delivery_locks: state.report_delivery_locks.clone(),
            sent_report_keys: state.sent_report_keys.clone(),
            failed_report_events: state.failed_report_events.clone(),
            dsh_service: state.dsh_service.clone(),
            pending_directives: state.pending_directives.clone(),
            directive_delivery_locks: state.directive_delivery_locks.clone(),
        }
    }
}

/// 启动管线（`LaunchService`、运行时解析）的共享服务，全部取 `AppState` 那一份。
impl From<&AppState> for LaunchCtx {
    fn from(state: &AppState) -> Self {
        Self {
            project_service: state.project_service.clone(),
            workspace_service: state.workspace_service.clone(),
            launch_history_service: state.launch_history_service.clone(),
            launch_profile_service: state.launch_profile_service.clone(),
            settings_service: state.settings_service.clone(),
            ssh_machine_service: state.ssh_machine_service.clone(),
            session_restore_service: state.session_restore_service.clone(),
            task_binding_service: state.task_binding_service.clone(),
            history_watch_manager: state.history_watch_manager.clone(),
            cli_registry: state.local_terminal_service.cli_registry().clone(),
            tasks: state.tasks.clone(),
        }
    }
}

/// axum 路由共享状态
#[derive(Clone)]
pub struct AppState {
    pub retry_gate: Arc<dispatch_retry::RetryGate>,
    /// 共享句柄：「更换令牌」后旧令牌在下一个请求即失效。
    pub token: crate::token::OrchestratorToken,
    /// cc-panes-web 代理专用的桥令牌（不注入任何会话，见 `bridge_auth`）。
    pub bridge_token: crate::token::OrchestratorToken,
    /// 远程调用方的访客令牌（只对 `/mcp` 有效，身份固定为授权里的 launchId）。
    pub guest_tokens: Arc<crate::guest_tokens::GuestTokenRegistry>,
    /// 来源地址策略：端口只因 `allowRemoteCallers` 对外开放时，非回环来源只认访客令牌。
    pub remote_peers: crate::remote_access::RemotePeerPolicy,
    pub started_at: u64,
    pub local_terminal_service: Arc<TerminalService>,
    /// 终端后端 + 建会话边界（docs/123 S6 第二片，复用 S5 的 `LaunchSessionBackend` 端口）：
    /// 工具经 `backend()` / `backend_kind()` 现读当前后端（daemon 晚到接管立刻可见），
    /// 建会话经 `create_session`。桌面实现是 `DesktopSessionBackend`
    /// （`TerminalBackendState` + `TauriSessionCreator`），由组合根 `start()` 组装。
    pub terminal_backend: Arc<dyn LaunchSessionBackend>,
    /// launch_task / runner 创建的会话也必须写出生凭证，否则 app 重启后被
    /// identity-mismatch 永久拦下（实测缺凭证会话里绝大多数是 launch_task 派发的 worker）。
    pub session_restore_service: Arc<SessionRestoreService>,
    pub provider_service: Arc<ProviderService>,
    pub launch_profile_service: Arc<LaunchProfileService>,
    pub shared_mcp_service: Arc<SharedMcpService>,
    pub mcp_config_service: Arc<cc_panes_core::services::McpConfigService>,
    pub project_service: Arc<ProjectService>,
    pub workspace_service: Arc<WorkspaceService>,
    pub ssh_machine_service: Arc<SshMachineService>,
    pub todo_service: Arc<TodoService>,
    pub memory_service: Arc<MemoryService>,
    pub task_binding_service: Arc<cc_panes_core::services::TaskBindingService>,
    pub task_queue_service: Arc<TaskQueueService>,
    pub spec_service: Arc<SpecService>,
    pub skill_service: Arc<SkillService>,
    pub external_skill_registry: Arc<ExternalSkillRegistry>,
    pub launch_history_service: Arc<LaunchHistoryService>,
    pub history_watch_manager: Arc<cc_panes_core::services::HistoryWatchManager>,
    // `NotificationService` / `CCChanService` 不在这里（docs/123 S6 第二片）：工具只经
    // `notifier` / `ui` 端口用到它们，具体服务由组合根 `start()` 交给端口实现。
    pub settings_service: Arc<SettingsService>,
    pub plan_archive_service: Arc<cc_panes_core::services::PlanArchiveService>,
    /// Runner Registry：项目运行实例 + 端口/PID 跟踪
    pub runner_service: Arc<cc_panes_core::services::RunnerService>,
    /// dsh 实例注册表：dsh leader 的回执投递要按 workspaceKey 实时解析端口
    pub dsh_service: Arc<cc_panes_core::services::DshService>,
    pub start_locks: Arc<StartLocks>,
    /// hook 驱动的会话状态机（阶段 2.2 引入）
    pub session_state_machine: Arc<cc_panes_core::services::SessionStateMachine>,
    /// 前端事件与往返查询端口（阶段 2.1）；生产实现 `ports::TauriUi`。
    pub ui: Arc<dyn ports::OrchestratorUi>,
    /// 桌面通知端口（阶段 2.2）；生产实现 `ports::TauriNotifier`。
    pub notifier: Arc<dyn ports::OrchestratorNotifier>,
    /// 惰性服务解析器（阶段 2.3），替代原来的 `AppHandle::try_state`。
    pub late_services: ports::LateServices,
    /// 工具 / 路由在本宿主上怎么处理（`HostSurfacePolicy`）与进门（`Admission`）（docs/123
    /// §8.4.1，S8b-0）；桌面 `HostSurface::desktop()`（`AllLocal` + `AlwaysAdmit`，快路径）。
    pub host_surface: host_surface::HostSurface,
    /// 「桌面执行」工具的函数体（S8b-0，规格名 `DesktopToolHost`）；桌面 `LocalDesktopTools`。
    pub ui_tools: Arc<dyn host_surface::UiToolHost>,
    /// 宿主专属值（docs/123 S6 第二片）：桌面放 `ports::DesktopLateServices`，宿主无关代码不读。
    pub host: crate::host_ports::HostExtensions,
    /// 内置浏览器（`BrowserTabManager` + 原生 webview）的 Tauri 边界（阶段 2.5）。
    pub browser_control: Arc<dyn BrowserControl>,
    pub app_paths: Arc<AppPaths>,
    pub tasks: Arc<Mutex<HashMap<String, TaskStatus>>>,
    /// REST 分端点限流（每端点一个滑动窗口桶）
    pub last_request_times: Arc<RestRateLimiter>,
    /// 前端查询的 pending 请求（request_id → oneshot 发送端）
    pub pending_queries: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<String>>>>,
    /// leader busy 时排队的 worker report（key = leader 的 PTY session_id），
    /// leader 状态跃迁回 Idle 时由状态机 listener 补投
    pub pending_worker_reports: Arc<Mutex<PendingReportMap>>,
    pub report_delivery_locks: Arc<ReportDeliveryLocks>,
    pub sent_report_keys: Arc<Mutex<SentReportCache>>,
    /// 已发射的 report 失败键，避免 leader 清理与发送失败并发时重复发事件。
    pub failed_report_events: Arc<Mutex<FailedReportCache>>,
    /// 目标会话 busy 时排队的通用 directive（key = 目标 PTY session_id）。
    pub pending_directives: Arc<Mutex<PendingDirectiveMap>>,
    pub directive_delivery_locks: Arc<DirectiveDeliveryLocks>,
    pub pipe_event_service: Arc<PipeEventService>,
    pub cursor_bridge_hub: Arc<CursorBridgeHub>,
    /// 活跃面板集：持有事件环与当前持有者，进程内生命周期。
    pub ai_panels: Arc<Mutex<AiPanelRegistry>>,
    /// 面板历史：跨重启持久化，按工作空间分组，只由用户显式删除。
    pub ai_panel_repo: Arc<cc_panes_core::repository::AiPanelRepository>,
    /// MCP 工具调用计数（docs/89 §5）：只计数不记内容，fire-and-forget 落本机 data.db。
    pub mcp_tool_call_stats_repo: Arc<cc_panes_core::repository::McpToolCallStatsRepository>,
}

pub async fn backend_call_for_state<T, F>(
    terminal_backend: Arc<dyn LaunchSessionBackend>,
    operation: F,
) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn TerminalBackend>) -> cc_panes_core::utils::AppResult<T> + Send + 'static,
{
    let backend = terminal_backend.backend();
    tokio::task::spawn_blocking(move || operation(backend))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

pub async fn backend_call<T, F>(state: &AppState, operation: F) -> std::result::Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<dyn TerminalBackend>) -> cc_panes_core::utils::AppResult<T> + Send + 'static,
{
    backend_call_for_state(state.terminal_backend.clone(), operation).await
}
