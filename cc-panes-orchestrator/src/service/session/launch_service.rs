//! 统一启动管线（docs/121 2.8）在 core：`cc_panes_core::services::session_launch::service`
//! （docs/121 3.3）。这里只留桌面组装与测试构建里的步骤轨迹。
use super::*;
use cc_panes_core::services::session_launch::CreatedTerminalSession;
use cc_panes_core::services::session_launch::LaunchService;
use cc_panes_core::utils::AppResult;

// ---- 桌面组装（docs/121 3.3）：`AppState` → `LaunchCtx` + `DesktopLaunchEnvironment` ----

/// REST / MCP 两个入口用的管线实例；每次调用现组装，只克隆 `Arc`。
pub fn desktop_launch_service(state: &AppState) -> LaunchService {
    LaunchService::new(
        LaunchCtx::from(state),
        Arc::new(DesktopLaunchEnvironment::from_app_state(state)),
    )
}

/// 桌面的 [`LaunchEnvironment`]：建会话后端 + `OrchestratorUi` 通告 + 测试构建里的步骤轨迹。
pub struct DesktopLaunchEnvironment {
    sessions: Arc<dyn LaunchSessionBackend>,
    ui: Arc<dyn ports::OrchestratorUi>,
}

impl DesktopLaunchEnvironment {
    pub fn from_app_state(state: &AppState) -> Self {
        Self {
            sessions: state.terminal_backend.clone(),
            ui: state.ui.clone(),
        }
    }
}

impl LaunchHistoryBackfill for DesktopLaunchEnvironment {
    fn spawn_launch_history_backfill(
        &self,
        launch_history_service: Arc<LaunchHistoryService>,
        request: LaunchHistoryBackfillRequest,
    ) {
        self.sessions
            .spawn_launch_history_backfill(launch_history_service, request);
    }
}

impl LaunchSessionBackend for DesktopLaunchEnvironment {
    fn backend(&self) -> Arc<dyn TerminalBackend> {
        self.sessions.backend()
    }

    fn backend_kind(&self) -> TerminalBackendKind {
        self.sessions.backend_kind()
    }

    fn create_session(
        &self,
        request: CoreCreateSessionRequest,
    ) -> AppResult<CreatedTerminalSession> {
        self.sessions.create_session(request)
    }
}

impl LaunchEnvironment for DesktopLaunchEnvironment {
    fn announce_launch(&self, event: &OrchestratorLaunchEvent) -> std::result::Result<(), String> {
        self.ui.announce_launch(event)
    }

    fn observe_step(&self, step: &'static str) {
        launch_service::trace_step(step);
    }
}

// ---- 步骤轨迹（只在测试构建里记录）----
// 回放账号、解析工作空间、提前挂派发绑定、建会话成功日志这几步彼此没有可观测的副作用，
// 顺序却是合并前就有的约束（见 `launch_paths_tests` 的顺序测试）。测试构建里按调用顺序
// 记进线程局部轨迹；生产构建里 `trace_step` 是空函数。

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static LAUNCH_STEP_TRACE: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(any(test, feature = "test-support"))]
pub fn trace_step(step: &'static str) {
    LAUNCH_STEP_TRACE.with(|trace| trace.borrow_mut().push(step));
}

#[cfg(not(any(test, feature = "test-support")))]
#[inline(always)]
pub fn trace_step(_step: &'static str) {}

/// 取走并清空当前线程的步骤轨迹。
#[cfg(any(test, feature = "test-support"))]
pub fn take_launch_step_trace() -> Vec<&'static str> {
    LAUNCH_STEP_TRACE.with(|trace| std::mem::take(&mut *trace.borrow_mut()))
}
