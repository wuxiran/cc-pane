//! daemon 当宿主时，桌面执行它经 S7 control WS 转发来的「桌面执行」工具（docs/123 §8.4.4 D1，
//! S8b-3a）。替换 `UnwiredUiToolDispatcher`：
//!
//! - **握手不变**：本模块只是 `UiToolDispatcher` 的一个实现，`uiCall` → `uiAccept` → `uiGo` /
//!   `uiCancel`、执行期限、取消都在 `ui_provider_link::UiProviderSession` 里。它只在收到 `uiGo`
//!   之后被调用；daemon 已判超时 / 已撤销的调用根本到不了这里。放行之后的取消是中止本 future
//!   （尽力而为：已经发生的副作用收不回）。
//! - **先查后跑**：工具必须在 `DESKTOP_OWNED_TOOLS` 里、且在 `uiCall.surface` 这个工具面上，
//!   否则回 `UI_TOOL_NOT_FORWARDABLE`（确定没执行）。拒绝的调用连「UI 提供者 `AppState`」都不构造。
//! - **同一个函数体**：通过的调用交给 [`LocalDesktopTools`]，执行的是本地调用时的同一个函数体
//!   （17 个桌面函数体 + crate 里 19 个 `#[tool]` 方法）。`Ok` → `uiResult.text`，
//!   `Err` → `uiResult.isError`（正文原样），与本地调用的结果与 `isError` 逐字相同。参数解析
//!   失败是例外：本地调用时 rmcp 回 JSON-RPC `invalid_params`，这里回 `UI_TOOL_INVALID_PARAMS`
//!   （正文逐字相同），由转发方还原成同一个协议错误。
//! - **调用方身份原样**：`callerLaunchId` / `callerBotId` 原样进 `UiToolCall`。
//!
//! 「UI 提供者 `AppState`」（`OrchestratorService::ui_provider_state`）在第一次真有转发调用时
//! 才构造，之后复用：不绑端口、不发 manifest、不装 listener / 驱动器 / 监督 / 扫描。
use super::*;
use crate::services::ui_provider_link::{UiDispatchOutcome, UiToolDispatcher};
use cc_panes_api::control::{codes, ToolSurface, UiCall, UiError};
use cc_panes_orchestrator::service::host_surface::{
    self, UiToolCall, UiToolHost, INVALID_PARAMS_PREFIX,
};
use futures_util::future::BoxFuture;
use std::sync::OnceLock;

/// 执行转发来的「桌面执行」工具的 `UiToolDispatcher`（S8b-3a）。
pub(crate) struct ForwardedToolDispatcher {
    source: Arc<StateSource>,
}

/// 「UI 提供者 `AppState`」：第一次用到时构造一次。
struct StateSource {
    state: OnceLock<AppState>,
    build: Box<dyn Fn() -> AppState + Send + Sync>,
}

impl StateSource {
    fn get(&self) -> AppState {
        self.state.get_or_init(|| (self.build)()).clone()
    }
}

impl ForwardedToolDispatcher {
    /// `build` 在第一次有调用通过检查时才跑（组合根：`ui_provider_state`）。
    pub(crate) fn lazy(build: impl Fn() -> AppState + Send + Sync + 'static) -> Self {
        Self {
            source: Arc::new(StateSource {
                state: OnceLock::new(),
                build: Box::new(build),
            }),
        }
    }

    /// 是否已经构造过 `AppState`（守卫测试用）。
    #[cfg(test)]
    pub(crate) fn state_built(&self) -> bool {
        self.source.state.get().is_some()
    }
}

/// 转发来的调用 → [`UiToolCall`]。工具不在 D、不在它的工具面上、或工具面不认识：
/// `UI_TOOL_NOT_FORWARDABLE`（确定没执行）。
pub(crate) fn forwarded_tool_call(call: UiCall) -> std::result::Result<UiToolCall, UiError> {
    let not_forwardable = |reason: String| UiError::new(codes::UI_TOOL_NOT_FORWARDABLE, reason);
    let surface = match call.surface {
        ToolSurface::Core => McpSurface::Core,
        ToolSurface::Full => McpSurface::Full,
        ToolSurface::Unknown => {
            return Err(not_forwardable(format!(
                "NOT_ON_SURFACE: {} was forwarded for an unknown MCP surface",
                call.tool
            )))
        }
    };
    host_surface::check_forwarded_call(&call.tool, surface).map_err(not_forwardable)?;
    Ok(UiToolCall {
        tool: call.tool,
        surface,
        args: call.args,
        caller_launch_id: call.caller_launch_id,
        caller_bot_id: call.caller_bot_id,
    })
}

/// 在 `state` 上执行一个已通过检查的转发调用：与本地调用同一个函数体。
/// - `Ok` → 文本结果；
/// - 参数解析失败（[`INVALID_PARAMS_PREFIX`]，函数体没跑）→ `UI_TOOL_INVALID_PARAMS`，正文与
///   rmcp 本地解析失败时逐字相同：本地调用时它是 JSON-RPC `invalid_params`，不是 `isError`；
/// - 其余 `Err` → `isError`，正文原样。
pub(crate) async fn run_forwarded(state: &AppState, call: UiToolCall) -> UiDispatchOutcome {
    match LocalDesktopTools.call(state, call).await {
        Ok(text) => UiDispatchOutcome::Text(text),
        Err(text) if text.starts_with(INVALID_PARAMS_PREFIX) => {
            UiDispatchOutcome::Failed(UiError::new(codes::UI_TOOL_INVALID_PARAMS, text))
        }
        Err(text) => UiDispatchOutcome::ToolError(text),
    }
}

impl UiToolDispatcher for ForwardedToolDispatcher {
    fn dispatch(&self, call: UiCall) -> BoxFuture<'static, UiDispatchOutcome> {
        // 检查在调用方（持着在途表的锁）里同步做完，只是纯函数；构造 AppState 留到 future 里。
        let checked = forwarded_tool_call(call);
        let source = self.source.clone();
        Box::pin(async move {
            let call = match checked {
                Ok(call) => call,
                Err(error) => {
                    warn!(code = %error.code, message = %error.message, "forwarded UI tool call refused");
                    return UiDispatchOutcome::Failed(error);
                }
            };
            let state = source.get();
            run_forwarded(&state, call).await
        })
    }
}

#[cfg(test)]
#[path = "forwarded_tools_tests.rs"]
mod tests;
