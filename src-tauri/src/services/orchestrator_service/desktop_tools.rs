//! 桌面专属 MCP 工具（Bot、Mesh、内置浏览器）的挂载适配（docs/123 S6 第三片）。
//!
//! `#[tool_router]` / `#[tool]` 生成的是固有方法，固有 impl 只能写在定义类型的 crate 里；
//! `McpToolHandler` 要搬进宿主无关的 `cc-panes-orchestrator`，这三组工具却要 src-tauri 的
//! `BotService` / `BotMeshService` / `BrowserOpenTabEvent` / `ScreenshotService`，所以写在
//! [`DesktopTools`] 上：它包着一份 `McpToolHandler` 并 `Deref` 过去，工具体里的
//! `self.state`、`self.caller_launch_record()` 一字不改。[`desktop_tool_router`] 再把
//! `ToolRouter<DesktopTools>` 的每条路由用 `ToolRoute::new_dyn` 重新包成
//! `ToolRouter<McpToolHandler>`（工具描述原样），由 `AppState.host_tools` 交给
//! `McpToolHandler::router_for_surface` 合并；`list_all` 按名字排序，golden 不受合并来源影响。
use super::*;
use cc_panes_orchestrator::service::host_surface::{
    UiToolCall, UiToolFuture, UiToolHost, UiToolOutcome,
};
use rmcp::handler::server::router::tool::ToolRoute;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::model::CallToolRequestParams;

/// 桌面工具的接收者：一份 `McpToolHandler` 的克隆。
#[derive(Clone)]
pub(super) struct DesktopTools(McpToolHandler);

impl DesktopTools {
    pub(super) fn new(handler: McpToolHandler) -> Self {
        Self(handler)
    }
}

impl std::ops::Deref for DesktopTools {
    type Target = McpToolHandler;

    fn deref(&self) -> &McpToolHandler {
        &self.0
    }
}

/// 桌面宿主追加的工具（`AppState.host_tools`）：Bot、Mesh、内置浏览器三组。
pub(super) fn desktop_tool_router() -> ToolRouter<McpToolHandler> {
    rehost_desktop_routes(
        DesktopTools::bot_tool_router()
            + DesktopTools::mesh_tool_router()
            + DesktopTools::browser_tool_router(),
    )
}

/// 把 `DesktopTools` 上的路由逐条改挂到 `McpToolHandler`：工具描述原样，调用时用调用方
/// handler 的克隆构造 `DesktopTools` 再转交原处理函数。
pub(super) fn rehost_desktop_routes(
    desktop: ToolRouter<DesktopTools>,
) -> ToolRouter<McpToolHandler> {
    let mut router = ToolRouter::new();
    for route in desktop.map.into_values() {
        let call = route.call;
        router.add_route(ToolRoute::new_dyn(
            route.attr,
            move |context: ToolCallContext<'_, McpToolHandler>| {
                let call = call.clone();
                Box::pin(async move {
                    let desktop = DesktopTools::new(context.service.clone());
                    let mut params = CallToolRequestParams::new(context.name);
                    if let Some(arguments) = context.arguments {
                        params = params.with_arguments(arguments);
                    }
                    if let Some(task) = context.task {
                        params = params.with_task(task);
                    }
                    call(ToolCallContext::new(
                        &desktop,
                        params,
                        context.request_context,
                    ))
                    .await
                })
            },
        ));
    }
    router
}

// ============ LocalDesktopTools（docs/123 S8b-0） ============

/// 桌面的 [`UiToolHost`]（规格名 `DesktopToolHost` 的桌面实现）：17 个「函数体只在桌面」的
/// 工具（`DESKTOP_HOSTED_TOOLS`）按名字执行今天的函数体。crate 里这些工具的声明只做一件事：
/// `self.run_ui_tool(call)`，于是桌面上的调用经本端口回到这里，行为不变。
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
    serde_json::from_value(args)
        .map_err(|error| format!("failed to deserialize parameters: {error}"))
}

/// 不是本端口执行的工具（不在 `DESKTOP_HOSTED_TOOLS` 里）。
pub(super) fn not_a_local_desktop_tool(tool: &str) -> String {
    format!("{tool} is not executed by LocalDesktopTools")
}

async fn run_local_desktop_tool(state: &AppState, call: UiToolCall) -> UiToolOutcome {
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
