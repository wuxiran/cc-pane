//! 统一启动管线（docs/121 2.8）在 core：`cc_panes_core::services::session_launch::service`
//! （docs/121 3.3）。这里只留桌面组装与测试构建里的步骤轨迹。
use super::*;
use cc_panes_core::services::session_launch::LaunchService;

// ---- 桌面组装（docs/121 3.3）：`AppState` → `LaunchCtx` + `DesktopLaunchEnvironment` ----

/// REST / MCP 两个入口用的管线实例；每次调用现组装，只克隆 `Arc`。
pub(super) fn desktop_launch_service(state: &AppState) -> LaunchService {
    LaunchService::new(
        LaunchCtx::from(state),
        Arc::new(DesktopLaunchEnvironment::from_app_state(state)),
    )
}

// ---- 步骤轨迹（只在测试构建里记录）----
// 回放账号、解析工作空间、提前挂派发绑定、建会话成功日志这几步彼此没有可观测的副作用，
// 顺序却是合并前就有的约束（见 `launch_paths_tests` 的顺序测试）。测试构建里按调用顺序
// 记进线程局部轨迹；生产构建里 `trace_step` 是空函数。

#[cfg(test)]
thread_local! {
    static LAUNCH_STEP_TRACE: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(super) fn trace_step(step: &'static str) {
    LAUNCH_STEP_TRACE.with(|trace| trace.borrow_mut().push(step));
}

#[cfg(not(test))]
#[inline(always)]
pub(super) fn trace_step(_step: &'static str) {}

/// 取走并清空当前线程的步骤轨迹。
#[cfg(test)]
pub(super) fn take_launch_step_trace() -> Vec<&'static str> {
    LAUNCH_STEP_TRACE.with(|trace| std::mem::take(&mut *trace.borrow_mut()))
}
