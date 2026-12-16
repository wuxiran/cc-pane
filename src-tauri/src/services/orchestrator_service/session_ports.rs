//! 阶段 2.4：`SessionCreator` 端口。
//!
//! orchestrator 侧建会话（MCP `launch_task`、REST `/api/launch-task`、`open_terminal_tab`、
//! runner）唯一依赖 Tauri 的地方是 `TerminalBackendState::create_session_with_recovery(&AppHandle, …)`
//! （daemon 换代复检、YOLO pin、Claude 目录信任、钥匙串密钥推送、脱敏网关预检都靠句柄取服务），
//! 外加 Codex 启动后的 launch-history backfill（`run_launch_history_backfill` 要句柄读设置、emit）。
//! 端口只包这两处边界：deadline、取消、晚到成功回收、出生凭证落库仍在
//! `create_backend_session_with_deadline` 里，测试用假实现替换创建边界后照样走真实路径。
use super::*;
use crate::services::terminal_backend_state::CreatedTerminalSession;
use crate::utils::AppResult;

pub(super) trait SessionCreator: Send + Sync {
    /// 阻塞调用（调用方放在 `spawn_blocking` 里）。`terminal` 是 AppState 持有的同一份
    /// 后端状态；返回的 `backend` 是实际建出会话的那个（daemon 掉线重连后可能是新后端），
    /// 凭证落库与超时回收都必须用它。
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession>;

    /// 后台补 Codex rollout id（不等待结果）。
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    );
}

/// 生产实现：只持有 `AppHandle`。
pub(super) struct TauriSessionCreator {
    app_handle: AppHandle,
}

impl TauriSessionCreator {
    pub(super) fn new(app_handle: AppHandle) -> Self {
        Self { app_handle }
    }
}

impl SessionCreator for TauriSessionCreator {
    fn create_session(
        &self,
        terminal: &TerminalBackendState,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        terminal.create_session_with_recovery(&self.app_handle, request)
    }

    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        tauri::async_runtime::spawn(crate::services::run_launch_history_backfill(
            self.app_handle.clone(),
            launch_history_service,
            request.launch_id,
            request.pty_session_id,
            request.cli_tool,
            request.runtime_kind,
            request.wsl_distro,
            request.project_path,
            request.workspace_path,
            request.after_ts,
        ));
    }
}

// ---- 桌面端的启动端口实现（docs/121 3.3）----

/// `AppState.terminal_backend` 的桌面实现：终端后端状态 + `SessionCreator`（Tauri 边界）。
/// 由组合根 `start()` 组装一次；`backend()` / `backend_kind()` 每次现读 `TerminalBackendState`。
#[derive(Clone)]
pub(super) struct DesktopSessionBackend {
    terminal_backend: Arc<TerminalBackendState>,
    session_creator: Arc<dyn SessionCreator>,
}

impl DesktopSessionBackend {
    pub(super) fn new(
        terminal_backend: Arc<TerminalBackendState>,
        session_creator: Arc<dyn SessionCreator>,
    ) -> Self {
        Self {
            terminal_backend,
            session_creator,
        }
    }
}

impl LaunchHistoryBackfill for DesktopSessionBackend {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.session_creator
            .spawn_launch_history_backfill(launch_history_service, request);
    }
}

impl LaunchSessionBackend for DesktopSessionBackend {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.terminal_backend.backend()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        self.terminal_backend.kind()
    }

    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.session_creator
            .create_session(&self.terminal_backend, request)
    }
}

#[cfg(test)]
/// 只有 backfill 能力的 `SessionCreator` 视图（旧签名的包装函数用）。
struct CreatorBackfill<'a>(&'a dyn SessionCreator);

#[cfg(test)]
impl LaunchHistoryBackfill for CreatorBackfill<'_> {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.0
            .spawn_launch_history_backfill(launch_history_service, request);
    }
}

// ---- 旧签名（`TerminalBackendState` + `SessionCreator`）的包装：只剩 2.4 特征测试调用
// （open_terminal_tab 自 docs/123 S6 第二片起直接经 AppState 的端口调 `launch_session`）----

#[cfg(test)]
/// 见 [`launch_session_with_backfill_start`]。
pub(super) async fn create_launch_session_with_backfill_start(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<((String, Option<String>, ResolvedLaunchProvider), String), String> {
    launch_session_with_backfill_start(
        Arc::new(DesktopSessionBackend::new(
            terminal_backend,
            session_creator,
        )),
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
    )
    .await
}

#[cfg(test)]
/// 见 [`spawn_codex_backfill_if_needed`]。
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_codex_launch_history_backfill_if_needed(
    session_creator: &dyn SessionCreator,
    launch_history_service: Arc<LaunchHistoryService>,
    cli_tool: CliTool,
    resume_id: Option<&str>,
    runtime_kind: &str,
    wsl_distro: Option<&str>,
    launch_id: &str,
    pty_session_id: &str,
    project_path: &str,
    launch_cwd: &str,
    after_ts: &str,
) -> bool {
    spawn_codex_backfill_if_needed(
        &CreatorBackfill(session_creator),
        launch_history_service,
        cli_tool,
        resume_id,
        runtime_kind,
        wsl_distro,
        launch_id,
        pty_session_id,
        project_path,
        launch_cwd,
        after_ts,
    )
}

#[cfg(test)]
/// 见 [`launch_session`]。
pub(super) async fn create_launch_session(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<(String, Option<String>, ResolvedLaunchProvider), String> {
    launch_session(
        Arc::new(DesktopSessionBackend::new(
            terminal_backend,
            session_creator,
        )),
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
    )
    .await
}

#[cfg(test)]
/// 见 [`create_session_with_deadline`]。
pub(super) async fn create_backend_session_with_deadline(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
) -> std::result::Result<
    (
        String,
        Arc<dyn TerminalBackend>,
        bool,
        Option<String>,
        ResolvedLaunchProvider,
    ),
    String,
> {
    create_session_with_deadline(
        Arc::new(DesktopSessionBackend::new(
            terminal_backend,
            session_creator,
        )),
        session_restore_service,
        request,
    )
    .await
}

/// 2.4 特征测试：假 `SessionCreator` 只替换「建会话」这一个边界，其余（deadline、
/// cancel_launch、晚到成功回收、凭证落库、resolved provider 回退）全走真实代码。
/// 两个可区分的后端：`terminal`（AppState 当前后端）与 `created`（创建者交回的后端），
/// 用来钉住每个动作落在哪一个后端上。
#[cfg(test)]
#[path = "session_ports_tests.rs"]
mod tests;
