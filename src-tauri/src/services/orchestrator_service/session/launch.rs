//! 启动 CLI 会话（docs/121 1.14）：launch_task 工具（管线在 `launch_service.rs`，2.8）、
//! 父会话推导与 tasks 表登记、建会话（带截止时间与晚到回收）和智能提交。
use super::*;
pub(super) use cc_panes_core::services::session_launch::create::*;
pub(super) use cc_panes_core::services::session_launch::{
    parse_provider_selection, record_launching_task, resolve_parent_session,
};

impl McpToolHandler {
    /// 见 [`resolve_parent_session`]。
    pub(super) fn resolve_parent_session_from_caller(
        &self,
        caller_launch_id: Option<String>,
    ) -> Option<String> {
        resolve_parent_session(
            &DesktopSessionBackend::from_app_state(&self.state),
            &self.state.launch_history_service,
            caller_launch_id,
        )
    }

    /// 见 [`record_launching_task`]。
    pub(super) fn record_launching_task(&self, task_id: &str, session_id: &str) {
        record_launching_task(&self.state.tasks, task_id, session_id);
    }
}

#[tool_router(router = launch_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 启动 CLI 会话（prompt）或恢复（resumeId），不建 TaskBinding；带父字段时等同 dispatch_task。
    /// 会话内请用 dispatch_task；本工具留给 ctl / UI。
    #[tool]
    pub(super) async fn launch_task(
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
        match desktop_launch_service(&self.state)
            .launch(LaunchSpec::from_mcp(params, caller_launch_id))
            .await
        {
            Ok(outcome) => outcome.mcp_json(),
            Err(error) => error.mcp_message(),
        }
    }
}
