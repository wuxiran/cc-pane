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
//
// `test-support` feature 会被 `cargo --workspace --all-features` 带进桌面二进制，所以轨迹
// 有上限：每个线程最多留最近 [`LAUNCH_STEP_TRACE_CAP`] 步，满了丢最旧的。测试先清空再跑
// 一次启动（几步），远到不了上限；误开 feature 的生产进程每线程也只多占这么点。

/// 每个线程最多保留的步骤数。
#[cfg(any(test, feature = "test-support"))]
const LAUNCH_STEP_TRACE_CAP: usize = 64;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static LAUNCH_STEP_TRACE: std::cell::RefCell<std::collections::VecDeque<&'static str>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

#[cfg(any(test, feature = "test-support"))]
pub fn trace_step(step: &'static str) {
    LAUNCH_STEP_TRACE.with(|trace| {
        let mut trace = trace.borrow_mut();
        if trace.len() >= LAUNCH_STEP_TRACE_CAP {
            trace.pop_front();
        }
        trace.push_back(step);
    });
}

#[cfg(not(any(test, feature = "test-support")))]
#[inline(always)]
pub fn trace_step(_step: &'static str) {}

/// 取走并清空当前线程的步骤轨迹。
#[cfg(any(test, feature = "test-support"))]
pub fn take_launch_step_trace() -> Vec<&'static str> {
    LAUNCH_STEP_TRACE.with(|trace| trace.borrow_mut().drain(..).collect())
}

#[cfg(test)]
mod step_trace_tests {
    use super::*;

    #[test]
    fn step_trace_is_bounded_and_keeps_the_latest_steps() {
        take_launch_step_trace();
        for _ in 0..LAUNCH_STEP_TRACE_CAP {
            trace_step("old");
        }
        trace_step("a");
        trace_step("b");
        let trace = take_launch_step_trace();
        assert_eq!(trace.len(), LAUNCH_STEP_TRACE_CAP);
        assert_eq!(&trace[trace.len() - 2..], ["a", "b"]);
        assert!(take_launch_step_trace().is_empty());
    }
}
