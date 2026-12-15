//! 桌面专属 MCP 工具（Bot、Mesh、内置浏览器）的桌面一侧（docs/123 S8b-0）：声明在
//! `cc_panes_orchestrator::service::{bot_tools, mesh_tools, browser_tools}`，函数体经
//! `UiToolHost` 端口回到这里的 [`LocalDesktopTools`]。
use super::*;
use cc_panes_orchestrator::service::host_surface::{
    UiToolCall, UiToolFuture, UiToolHost, UiToolOutcome, CRATE_BODIED_DESKTOP_TOOLS,
    INVALID_PARAMS_PREFIX,
};

// ============ LocalDesktopTools（docs/123 S8b-0） ============

/// 桌面的 [`UiToolHost`]（规格名 `DesktopToolHost` 的桌面实现）：「桌面执行」的 39 个工具
/// （`DESKTOP_OWNED_TOOLS`）按名字执行今天的函数体。
/// - 17 个「函数体只在桌面」的（`DESKTOP_HOSTED_TOOLS`）：crate 里的声明只做一件事——
///   `self.run_ui_tool(call)`，于是桌面上的本地调用经本端口回到这里，行为不变。
/// - 其余 22 个（`CRATE_BODIED_DESKTOP_TOOLS`）：本地调用照旧在路由里执行，到不了这里；
///   daemon 转发来的调用（S8b-3a，[`super::forwarded_tools`]）经这里按名执行 crate 里的
///   **同一个** `#[tool]` 方法。
///
/// 实现不持有 `AppState`（`AppState.ui_tools` 就挂着它，持有会成 `Arc` 环），由调用方传入。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct LocalDesktopTools;

impl UiToolHost for LocalDesktopTools {
    fn call<'a>(&'a self, state: &'a AppState, call: UiToolCall) -> UiToolFuture<'a> {
        Box::pin(run_local_desktop_tool(state, call))
    }
}

/// 转发来的参数按工具的参数类型解析。经 MCP 进来的调用 rmcp 已经按同一类型校验过，
/// 这里失败只可能是跨进程转发来的坏参数。
fn tool_params<T: serde::de::DeserializeOwned>(
    args: serde_json::Value,
) -> std::result::Result<T, String> {
    serde_json::from_value(args).map_err(|error| format!("{INVALID_PARAMS_PREFIX}{error}"))
}

/// 不是本端口执行的工具（不在 `DESKTOP_OWNED_TOOLS` 里）。
pub(super) fn not_a_local_desktop_tool(tool: &str) -> String {
    format!("{tool} is not executed by LocalDesktopTools")
}

async fn run_local_desktop_tool(state: &AppState, call: UiToolCall) -> UiToolOutcome {
    if CRATE_BODIED_DESKTOP_TOOLS.contains(&call.tool.as_str()) {
        let tool = call.tool.clone();
        return McpToolHandler::for_direct_call(state.clone(), call.surface)
            .run_crate_bodied_desktop_tool(call)
            .await
            .unwrap_or_else(|| Err(not_a_local_desktop_tool(&tool)));
    }
    let UiToolCall {
        tool,
        args,
        caller_launch_id,
        caller_bot_id,
        surface: _,
    } = call;
    Ok(match tool.as_str() {
        // Bot（3）
        "create_bot" => bot_tools::create_bot(state, tool_params(args)?).await,
        "update_bot" => {
            bot_tools::update_bot(state, tool_params(args)?, caller_bot_id.as_deref()).await
        }
        "get_bot" => bot_tools::get_bot(state, tool_params(args)?),
        // Mesh（2）
        "list_contacts" => mesh_tools::list_contacts(state, tool_params(args)?).await,
        "message_contact" => {
            mesh_tools::message_contact(state, tool_params(args)?, caller_bot_id).await
        }
        // 内置浏览器（12）
        "open_browser_tab" => {
            browser_tools::open_browser_tab(state, tool_params(args)?, caller_launch_id.as_deref())
                .await
        }
        "browser_navigate" => browser_tools::browser_navigate(state, tool_params(args)?).await,
        "browser_evaluate" => browser_tools::browser_evaluate(state, tool_params(args)?).await,
        "browser_screenshot" => browser_tools::browser_screenshot(state, tool_params(args)?).await,
        "browser_click" => browser_tools::browser_click(state, tool_params(args)?).await,
        "browser_list_tabs" => browser_tools::browser_list_tabs(state).await,
        "browser_snapshot" => browser_tools::browser_snapshot(state, tool_params(args)?).await,
        "browser_click_element" => {
            browser_tools::browser_click_element(state, tool_params(args)?).await
        }
        "browser_fill" => browser_tools::browser_fill(state, tool_params(args)?).await,
        "browser_press_key" => browser_tools::browser_press_key(state, tool_params(args)?).await,
        "browser_scroll" => browser_tools::browser_scroll(state, tool_params(args)?).await,
        "browser_close" => browser_tools::browser_close(state, tool_params(args)?).await,
        other => return Err(not_a_local_desktop_tool(other)),
    })
}
