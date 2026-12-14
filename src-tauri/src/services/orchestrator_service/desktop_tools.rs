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
