//! 传输层 DTO 与 core 启动管线输入输出之间的转换（docs/123 S6 自 src-tauri
//! `session/launch_spec.rs` 搬入）。
use crate::mcp::params_dispatch::McpLaunchTaskParams;
use crate::transport::rest_launch::{LaunchTaskRequest, LaunchTaskResponse};
use cc_panes_core::services::session_launch::spec::{LaunchOutcome, LaunchSpec, LaunchSurface};

// ---- 传输层的 DTO 转换（REST `LaunchTaskRequest` / `LaunchTaskResponse`、MCP
// `McpLaunchTaskParams` 是本 crate 的类型，`LaunchSpec` / `LaunchOutcome` 在 core）。写成扩展
// trait，调用点仍是 `LaunchSpec::from_rest(req)` / `outcome.into_rest_response()`。名字里的
// `Desktop` 是搬移前的历史名，daemon 宿主（S8）同样用它；改名留到工具与 REST handler 搬完。

/// 两个入口的参数 → [`LaunchSpec`]。
pub trait DesktopLaunchSpec: Sized {
    fn from_rest(req: LaunchTaskRequest) -> Self;
    fn from_mcp(params: McpLaunchTaskParams, caller_launch_id: Option<String>) -> Self;
}

impl DesktopLaunchSpec for LaunchSpec {
    fn from_rest(req: LaunchTaskRequest) -> Self {
        Self {
            surface: LaunchSurface::Rest,
            project_path: req.project_path,
            prompt: req.prompt,
            resume_id: req.resume_id,
            provider_id: req.provider_id,
            provider_account_id: req.provider_account_id,
            model_id: req.model_id,
            cwd: req.cwd,
            permission_mode: req.permission_mode,
            profile_id: req.profile_id,
            provider_selection: req.provider_selection,
            workspace_name: req.workspace_name,
            runtime_kind: req.runtime_kind,
            title: req.title,
            pane_id: req.pane_id,
            layout_id: req.layout_id,
            layout_name: req.layout_name,
            cli_tool: req.cli_tool,
            placement: req.placement,
            workspace_path: req.workspace_path,
            fork_session_id: None,
            allow_resume_with_prompt: false,
            adapter_options: None,
            dispatch_binding_id: None,
            dispatch_task_id: None,
            caller_launch_id: None,
            launch_fence: None,
        }
    }

    /// 父字段、结果 schema、绑定元数据、继承归属与派发来源只给持久化派发用，
    /// 走到这里时已由 `launch_task` / `run_durable_dispatch` 处理掉。
    fn from_mcp(params: McpLaunchTaskParams, caller_launch_id: Option<String>) -> Self {
        // 派发指定的推理强度走 adapter option `effort`（同启动档的键，请求覆盖启动档），
        // 只作用于这一次会话。无效值已在入口报错。
        let mut adapter_options = params.adapter_options;
        if let Ok(Some(effort)) =
            crate::mcp::params_dispatch::normalized_effort(params.effort.as_deref())
        {
            adapter_options
                .get_or_insert_with(Default::default)
                .insert("effort".to_string(), serde_json::Value::String(effort));
        }
        Self {
            surface: LaunchSurface::Mcp,
            project_path: params.project_path,
            prompt: params.prompt,
            resume_id: params.resume_id,
            provider_id: params.provider_id,
            provider_account_id: params.provider_account_id,
            model_id: params.model_id,
            cwd: params.cwd,
            permission_mode: params.permission_mode,
            profile_id: params.profile_id,
            provider_selection: params.provider_selection,
            workspace_name: params.workspace_name,
            runtime_kind: params.runtime_kind,
            title: params.title,
            pane_id: params.pane_id,
            layout_id: params.layout_id,
            layout_name: params.layout_name,
            cli_tool: params.cli_tool,
            placement: params.placement,
            workspace_path: None,
            fork_session_id: params.fork_session_id,
            allow_resume_with_prompt: params.allow_resume_with_prompt,
            adapter_options,
            dispatch_binding_id: params.dispatch_binding_id,
            dispatch_task_id: params.dispatch_task_id,
            caller_launch_id,
            launch_fence: params.launch_fence,
        }
    }
}

/// [`LaunchOutcome`] → REST 响应。
pub trait RestLaunchOutcome {
    fn into_rest_response(self) -> LaunchTaskResponse;
}

impl RestLaunchOutcome for LaunchOutcome {
    /// REST 响应：没有 `launchId`，空的可选字段省略。
    fn into_rest_response(self) -> LaunchTaskResponse {
        LaunchTaskResponse {
            task_id: self.task_id,
            session_id: self.session_id,
            status: "launching".to_string(),
            runtime_kind: self.runtime_kind.to_string(),
            runtime_source: self.runtime_source.to_string(),
            launch_profile_id: self.launch_profile_id,
            notice: self.notice,
            provider_id: self.provider_id,
            provider_account_id: self.provider_account_id,
            launch_warnings: self.launch_warnings,
        }
    }
}
