//! `impl ServerHandler for McpToolHandler`：call_tool 调用计数与宿主策略 / 进门拦截、list_tools / get_tool、
//! 各工具面的 get_info instructions。
use super::*;

// 不用 `#[tool_handler]`：宏会无条件生成 call_tool/list_tools/get_tool 且不可拦截，
// 这里手写三个方法（与 rmcp-macros 1.3 生成物逐字等价），差异只在 call_tool 委托
// tool_router 前：单点调用计数（docs/89 §5 埋点），然后宿主策略与进门（docs/123
// §8.4.2，桌面上都是中性的）。全部工具的分发仍走
// tool_router，逐工具零改动（各工具面的工具数见 crate 根的 testdata/mcp_tool_catalog.golden.json）。
impl ServerHandler for McpToolHandler {
    async fn call_tool(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> std::result::Result<rmcp::model::CallToolResult, rmcp::ErrorData> {
        // 单一拦截点：只记工具名，不碰参数/内容。fire-and-forget，
        // 计数失败仅打日志，绝不影响工具调用本身。
        {
            let repo = self.state.mcp_tool_call_stats_repo.clone();
            let tool_name = request.name.to_string();
            tokio::task::spawn_blocking(move || {
                if let Err(error) = repo.record_call(&tool_name) {
                    warn!("[mcp-stats] record_call({}) failed: {}", tool_name, error);
                }
            });
        }
        // docs/123 §8.4.2：先策略（`Unavailable` 直接回，不进门、不进路由），再进门（凭证
        // 持有到本次调用结束），最后进路由或转发。桌面的策略与进门都是中性的
        // （`AllLocal` / `AlwaysAdmit`），所以桌面上这一段等于直接进路由。
        let (forward, _admitted) = match self.state.host_surface.tool_preflight(&request.name) {
            host_surface::ToolPreflight::Reject(result) => return Ok(result),
            host_surface::ToolPreflight::Proceed { forward, guard } => (forward, guard),
        };
        if request.name == "update_task_binding"
            && request.arguments.as_ref().is_some_and(|a| {
                a.get("metadata")
                    .and_then(|m| m.get("codeReview"))
                    .is_some()
            })
        {
            let args = request.arguments.as_mut().expect("validated arguments");
            let caller = resolve_caller_session_id(&self.state, &context.extensions).ok();
            let reviewer = args
                .get("id")
                .and_then(|v| v.as_str())
                .and_then(|id| self.state.task_binding_service.get(id).ok().flatten());
            if caller.is_none()
                || reviewer.as_ref().and_then(|r| r.session_id.as_ref()) != caller.as_ref()
                || ["sessionId", "role", "parentId"]
                    .iter()
                    .any(|k| args.get(*k).is_some_and(|v| !v.is_null()))
            {
                return Ok(rmcp::model::CallToolResult::error(vec![
                    rmcp::model::Content::text("只有已绑定的 reviewer 会话可以提交代码评审"),
                ]));
            }
            // Recheck this identity inside the binding transaction if the worker
            // gets rebound while the MCP request is being dispatched.
            if let Some(review) = args
                .get_mut("metadata")
                .and_then(|m| m.get_mut("codeReview"))
                .and_then(|v| v.as_object_mut())
            {
                review.insert("sessionId".into(), serde_json::json!(caller));
            }
        }
        if let Err(error) = leader_guard::check_mcp(
            &self.state,
            &context.extensions,
            &request.name,
            request.arguments.as_ref(),
        ) {
            return Ok(rmcp::model::CallToolResult::error(vec![
                rmcp::model::Content::text(error),
            ]));
        }
        if forward {
            let invocation = host_surface::UiToolInvocation::from_parts(
                &request.name,
                request.arguments.as_ref(),
                &context.extensions,
            );
            let content = |text| vec![rmcp::model::Content::text(text)];
            let call = invocation.into_call(self.surface);
            // rmcp sets ct on notifications/cancelled but keeps polling the handler.
            // Drop the round trip to withdraw it, and pass ct through so uiAccept can
            // observe cancellation even before this task gets scheduled again.
            let reply = tokio::select! {
                biased;
                _ = context.ct.cancelled() => return Err(rmcp::ErrorData::new(
                    rmcp::model::ErrorCode(-32800), "Request cancelled", None,
                )),
                reply = self.state.ui_tools.forward(&self.state, call, Some(context.ct.clone())) => reply,
            };
            return match reply {
                Ok(text) => Ok(rmcp::model::CallToolResult::success(content(text))),
                Err(host_surface::ForwardError::Tool(text)) => {
                    Ok(rmcp::model::CallToolResult::error(content(text)))
                }
                Err(host_surface::ForwardError::InvalidParams(message)) => {
                    Err(rmcp::ErrorData::invalid_params(message, None))
                }
            };
        }
        let tcc = rmcp::handler::server::tool::ToolCallContext::new(self, request, context);
        self.tool_router.call(tcc).await
    }

    async fn list_tools(
        &self,
        _request: Option<rmcp::model::PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> std::result::Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        Ok(rmcp::model::ListToolsResult {
            tools: self.tool_router.list_all(),
            meta: None,
            next_cursor: None,
        })
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        self.tool_router.get(name).cloned()
    }

    fn get_info(&self) -> ServerInfo {
        // instructions 每轮常驻，只留一眼能用上的；教学细节在 ccpanes-mcp-guide skill（按需加载）。
        let instructions = match self.surface {
            McpSurface::Core => {
                let browser = self
                    .state
                    .settings_service
                    .get_settings()
                    .general
                    .agent_browser;
                let ego_installed =
                    cc_panes_core::services::environment_check::ego_browser_installed();
                format!(
                    "CC-Panes Orchestrator (core)：会话、派发、编排、plan、memory、内置浏览器。\n{}{}",
                    browser_instruction_line(browser, ego_installed),
                    concat!(
                        "终端: open_terminal_tab(cwd?, command?) 开用户可见的普通 shell 标签 → sessionId → submit_to_session / get_session_output。\n",
                        "跨面板: list_panes 查 tabs[].id → message_tab(tabId, message)；tabId 跨重启稳定，目标忙时排队。\n",
                        "画布: canvas_get 看工作台画布（卡片 / 区域框 / 连线 links）→ canvas_edit(op=…) 挪卡、分组、整理、聚焦、连线 link/unlink。\n",
                        "内嵌图: 在 Agent Chat 对话标签（不是终端）里，回复中的 ```html-preview 围栏（静态 HTML / 内联 SVG，不跑脚本、不联网）和 ```mermaid 会直接显示成图。\n",
                        "派发: dispatch_task(parentBindingId=你的 leader 绑定) 后结束本轮——worker 完成/失败/卡住会以 [worker-report]/[worker-alert] 叫醒你，别轮询；失败可 retry_task（满 3 次熔断交用户）。无 parent 时才 wait_for_session。\n",
                        "管理工作空间 / 启动档 / 共享 MCP 等不在此面：用 shell 运行 cc-panes-ctl（见 ccpanes-admin skill）。",
                    ),
                )
            }
            McpSurface::Full => concat!(
                "CC-Panes Orchestrator (full)：全部工具，供 cc-panes-ctl 与 UI 使用。\n",
                "会话内请用 /mcp（core）。",
            )
            .to_string(),
        };
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(instructions)
    }
}
