//! 启动 CLI 会话（docs/121 1.14）：launch_task 工具（管线在 `launch_service.rs`，2.8）、
//! 父会话推导与 tasks 表登记、建会话（带截止时间与晚到回收）和智能提交。
use super::*;
use cc_panes_core::models::task_binding::SessionLeaderRequest;
pub use cc_panes_core::services::session_launch::create::*;
pub use cc_panes_core::services::session_launch::{
    parse_provider_selection, record_launching_task, resolve_parent_session,
    validate_launch_choices,
};

impl McpToolHandler {
    /// 见 [`resolve_parent_session`]。
    pub fn resolve_parent_session_from_caller(
        &self,
        caller_launch_id: Option<String>,
    ) -> Option<String> {
        resolve_parent_session(
            self.state.terminal_backend.as_ref(),
            &self.state.launch_history_service,
            caller_launch_id,
        )
    }

    /// 持久化派发在登记父会话 leader、建绑定**之前**先跑启动管线会做的输入校验
    /// （docs/121 2.8b）：cliTool → providerSelection → permissionMode（与启动管线同一个
    /// [`validate_launch_choices`]，所以已注册但不能编排的 CLI 如 gemini 在这里就被拒），以及
    /// 空白 prompt。这些都是管线里才有、派发计划（`TaskDispatchService::plan`）没有的检查；
    /// 不先跑的话，派发会留下已登记的 leader 和失败的子任务。
    pub fn validate_durable_launch_inputs(
        &self,
        launch: &McpLaunchTaskParams,
    ) -> std::result::Result<(), String> {
        validate_launch_choices(
            self.state.local_terminal_service.cli_registry(),
            launch.cli_tool.as_deref(),
            launch.provider_selection.as_deref(),
            launch.permission_mode.as_deref(),
        )?;
        if launch
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.trim().is_empty())
        {
            return Err("prompt 不能为空".to_string());
        }
        crate::mcp::params_dispatch::normalized_effort(launch.effort.as_deref())?;
        Ok(())
    }

    /// 只带显式 `parentSessionId`（没有 `parentBindingId`）的派发：父会话已有绑定就用它（按会话
    /// 查，同 `find_task_binding_by_session`）；没有绑定时，只有终端后端报告这个会话、且状态不是
    /// 终态（退出的会话会以 Exited 保留几分钟）才为它登记一个 leader（docs/121 2.8b）。返回的
    /// id 当作 `parentBindingId`，子任务因此有 `parent_id`，`report_to_leader` 与
    /// `[worker-report]` 推送照常工作。会话不活着返回 `None`：不挂父任务，父会话只记在信封里
    /// （修复前的行为），不给死会话造 leader。新 leader 的项目 / 工作空间 / CLI 取父会话的
    /// launch_history，查不到时用子任务的。
    pub fn adopt_parent_session_binding(
        &self,
        parent_session_id: &str,
        launch: &McpLaunchTaskParams,
        workspace_name: Option<String>,
    ) -> std::result::Result<Option<String>, String> {
        let session_id = parent_session_id.trim();
        let service = &self.state.task_binding_service;
        if let Some(existing) = service
            .find_by_session_id(session_id)
            .map_err(|error| format!("查询父会话绑定失败: {}", error))?
        {
            return Ok(Some(existing.id));
        }
        let alive = self
            .state
            .terminal_backend
            .backend()
            .get_session_status(session_id)
            .ok()
            .flatten()
            // 退出的会话还会保留几分钟（状态 Exited），存在不等于活着。
            .is_some_and(|status| !status.status.is_terminal());
        if !alive {
            warn!(
                parent_session_id = session_id,
                "dispatch parentSessionId is not a live session; child stays unlinked"
            );
            return Ok(None);
        }
        let history = self
            .state
            .launch_history_service
            .find_by_pty_session_id(session_id)
            .ok()
            .flatten();
        let request = match history {
            Some(record) => SessionLeaderRequest {
                session_id: session_id.to_string(),
                project_path: record.project_path,
                workspace_name: record.workspace_name,
                cli_tool: Some(record.cli_tool),
            },
            None => SessionLeaderRequest {
                session_id: session_id.to_string(),
                project_path: launch.project_path.clone(),
                workspace_name,
                cli_tool: None,
            },
        };
        service
            .find_or_register_session_leader(request)
            .map(|binding| Some(binding.id))
            .map_err(|error| format!("登记父会话 leader 失败: {}", error))
    }

    /// 见 [`record_launching_task`]。
    pub fn record_launching_task(&self, task_id: &str, session_id: &str) {
        record_launching_task(&self.state.tasks, task_id, session_id);
    }
}

#[tool_router(router = launch_tool_router, vis = "pub")]
impl McpToolHandler {
    /// 启动 CLI 会话（prompt）或恢复（resumeId），不建 TaskBinding；带父字段时等同 dispatch_task。
    /// 会话内请用 dispatch_task；本工具留给 ctl / UI。
    #[tool]
    pub async fn launch_task(
        &self,
        Parameters(params): Parameters<McpLaunchTaskParams>,
        extensions: Extensions,
    ) -> String {
        if params.parent_binding_id.is_some() || params.parent_session_id.is_some() {
            return self.run_durable_dispatch(params, extensions).await;
        }
        let is_resume = params.resume_id.is_some();
        let prompt_len = params.prompt.as_ref().map(|p| p.len()).unwrap_or(0);
        info!(project = %params.project_path, prompt_len, is_resume, "mcp::launch_task");

        // 从 HTTP 请求 URL 上的 `?launchId=...` 提取 caller launch_id（由 cli-adapters
        // 在写 MCP URL 时附带）。读不到时调用方可能不是 cc-pane 启动的 Claude（外部
        // claude code、REST、测试），此时父信息留空 → 顶层编号。
        let caller_launch_id = caller_launch_id_from_extensions(&extensions);
        if let Err(error) = crate::mcp::params_dispatch::normalized_effort(params.effort.as_deref())
        {
            return format!("错误: {}", error);
        }
        match desktop_launch_service(&self.state)
            .launch(LaunchSpec::from_mcp(params, caller_launch_id))
            .await
        {
            Ok(outcome) => outcome.mcp_json(),
            Err(error) => error.mcp_message(),
        }
    }
}
