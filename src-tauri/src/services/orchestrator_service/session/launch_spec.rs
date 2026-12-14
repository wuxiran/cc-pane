//! 统一启动管线的输入输出（docs/121 2.8）：入口标记 [`LaunchSurface`]、两个入口参数的并集
//! [`LaunchSpec`]，以及按入口分别渲染的 [`LaunchError`] / [`LaunchOutcome`]。管线本身见
//! `launch_service.rs`。
use super::*;

/// 启动请求从哪个入口进来。决定错误渲染之外的少数几处行为差异（见模块文档）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchSurface {
    Rest,
    Mcp,
}

impl LaunchSurface {
    pub(super) fn log_tag(self) -> &'static str {
        match self {
            LaunchSurface::Rest => "REST::launch_task",
            LaunchSurface::Mcp => "mcp::launch_task",
        }
    }
}

/// 一次启动的输入：两个入口参数的并集。只属于一侧的字段在另一侧恒为空 / false。
pub(super) struct LaunchSpec {
    pub(super) surface: LaunchSurface,
    pub(super) project_path: String,
    pub(super) prompt: Option<String>,
    pub(super) resume_id: Option<String>,
    pub(super) provider_id: Option<String>,
    pub(super) provider_account_id: Option<String>,
    pub(super) model_id: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) permission_mode: Option<String>,
    pub(super) profile_id: Option<String>,
    pub(super) provider_selection: Option<String>,
    pub(super) workspace_name: Option<String>,
    pub(super) runtime_kind: Option<String>,
    pub(super) title: Option<String>,
    pub(super) pane_id: Option<String>,
    pub(super) layout_id: Option<String>,
    pub(super) layout_name: Option<String>,
    pub(super) cli_tool: Option<String>,
    pub(super) placement: Option<String>,
    /// REST only：调用方指定的工作空间根，优先于工作空间解析结果。
    pub(super) workspace_path: Option<String>,
    /// MCP only：要分叉的源会话。
    pub(super) fork_session_id: Option<String>,
    /// MCP 内部（cursor bridge）：允许 resume 同时带 prompt。
    pub(super) allow_resume_with_prompt: bool,
    /// MCP 内部（cursor bridge / fork）：适配器选项。
    pub(super) adapter_options: Option<HashMap<String, serde_json::Value>>,
    /// MCP 内部（dispatch_task）：已建好的持久化 TaskBinding 与派发任务 id。
    pub(super) dispatch_binding_id: Option<String>,
    pub(super) dispatch_task_id: Option<String>,
    /// MCP only：调用方 MCP URL 上的 `?launchId=`，用来推导父会话。
    pub(super) caller_launch_id: Option<String>,
}

impl LaunchSpec {
    /// resume / fork 的源会话 id：回放账号与解析运行时都用它。
    pub(super) fn source_session_id(&self) -> Option<&str> {
        self.resume_id
            .as_deref()
            .or(self.fork_session_id.as_deref())
    }
}

/// 启动失败。文本按入口分别渲染，保持合并前的原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LaunchError {
    PromptAndResume,
    ResumeAndFork,
    MissingInput,
    InvalidForkSessionId,
    EmptyPrompt,
    EmptyResumeId,
    ProjectNotRegistered(String),
    ForkUnsupported(String),
    /// 解析器原样给出的错误串（cliTool、providerSelection、permissionMode、运行时、cwd、
    /// 启动档、fork 环境）。
    Invalid(String),
    CreateSession {
        runtime_notice: Option<String>,
        error: String,
    },
}

impl LaunchError {
    fn runtime_notice_prefix(runtime_notice: &Option<String>) -> String {
        runtime_notice
            .as_deref()
            .map(|notice| format!("{} ", notice))
            .unwrap_or_default()
    }

    pub(super) fn rest_status(&self) -> StatusCode {
        match self {
            LaunchError::CreateSession { .. } => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST,
        }
    }

    /// REST `ApiError.error`。fork 三种在 REST 上不可达（REST 没有 forkSessionId），
    /// 文本只为穷尽匹配。
    pub(super) fn rest_message(&self) -> String {
        match self {
            LaunchError::PromptAndResume => "Cannot provide both 'prompt' and 'resumeId'".into(),
            LaunchError::ResumeAndFork => {
                "Cannot provide both 'resumeId' and 'forkSessionId'".into()
            }
            LaunchError::MissingInput => "Must provide either 'prompt' or 'resumeId'".into(),
            LaunchError::InvalidForkSessionId => "'forkSessionId' is not a valid session id".into(),
            LaunchError::EmptyPrompt => "'prompt' cannot be empty".into(),
            LaunchError::EmptyResumeId => "'resumeId' cannot be empty".into(),
            LaunchError::ProjectNotRegistered(path) => {
                format!("Project path '{}' is not registered", path)
            }
            LaunchError::ForkUnsupported(cli) => format!("CLI '{}' does not support forking", cli),
            LaunchError::Invalid(error) => error.clone(),
            LaunchError::CreateSession {
                runtime_notice,
                error,
            } => format!(
                "Failed to create session: {}{}",
                Self::runtime_notice_prefix(runtime_notice),
                error
            ),
        }
    }

    /// MCP 工具返回的错误文本。
    pub(super) fn mcp_message(&self) -> String {
        match self {
            LaunchError::PromptAndResume => "错误: prompt 和 resumeId 互斥，不能同时提供".into(),
            LaunchError::ResumeAndFork => {
                "错误: resumeId 和 forkSessionId 互斥，不能同时提供".into()
            }
            LaunchError::MissingInput => {
                "错误: 必须提供 prompt、resumeId 或 forkSessionId 其中之一".into()
            }
            LaunchError::InvalidForkSessionId => "错误: forkSessionId 不是合法的会话 ID".into(),
            LaunchError::EmptyPrompt => "错误: prompt 不能为空".into(),
            LaunchError::EmptyResumeId => "错误: resumeId 不能为空".into(),
            LaunchError::ProjectNotRegistered(path) => format!("错误: 项目路径 '{}' 未注册", path),
            LaunchError::ForkUnsupported(cli) => {
                format!("错误: CLI '{}' 不支持分叉（目前支持 claude、codex）", cli)
            }
            LaunchError::Invalid(error) => format!("错误: {}", error),
            LaunchError::CreateSession {
                runtime_notice,
                error,
            } => format!(
                "错误: 创建会话失败: {}{}",
                Self::runtime_notice_prefix(runtime_notice),
                error
            ),
        }
    }
}

/// 启动成功的结果；两个入口各自挑字段渲染。
#[derive(Debug, Clone)]
pub(super) struct LaunchOutcome {
    pub(super) task_id: String,
    pub(super) session_id: String,
    pub(super) launch_id: String,
    pub(super) runtime_kind: &'static str,
    pub(super) runtime_source: &'static str,
    pub(super) launch_profile_id: Option<String>,
    /// 运行时提示，REST 另并上 launch_history 落库失败的降级说明。
    pub(super) notice: Option<String>,
    pub(super) provider_id: Option<String>,
    pub(super) provider_account_id: Option<String>,
}

impl LaunchOutcome {
    /// MCP 回执：带 `launchId`，启动档叫 `profileId`，空的可选字段显式 null。
    pub(super) fn mcp_json(&self) -> String {
        serde_json::json!({
            "taskId": self.task_id,
            "sessionId": self.session_id,
            "launchId": self.launch_id,
            "status": "launching",
            "runtimeKind": self.runtime_kind,
            "runtimeSource": self.runtime_source,
            "profileId": self.launch_profile_id,
            "notice": self.notice,
            // 实际用的供应商和账号（成对）；dispatch_task 把它们写进派发信封，重派时回到同一对。
            "providerId": self.provider_id,
            "providerAccountId": self.provider_account_id
        })
        .to_string()
    }
}

// ---- 桌面传输层的 DTO 转换（REST `LaunchTaskRequest` / `LaunchTaskResponse`、MCP
// `McpLaunchTaskParams` 都是 src-tauri 的类型）。写成扩展 trait，调用点仍是
// `LaunchSpec::from_rest(req)` / `outcome.into_rest_response()`。

/// 两个入口的参数 → [`LaunchSpec`]。
pub(super) trait DesktopLaunchSpec: Sized {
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
        }
    }

    /// 父字段、结果 schema、绑定元数据、继承归属与派发来源只给持久化派发用，
    /// 走到这里时已由 `launch_task` / `run_durable_dispatch` 处理掉。
    fn from_mcp(params: McpLaunchTaskParams, caller_launch_id: Option<String>) -> Self {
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
            adapter_options: params.adapter_options,
            dispatch_binding_id: params.dispatch_binding_id,
            dispatch_task_id: params.dispatch_task_id,
            caller_launch_id,
        }
    }
}

/// [`LaunchOutcome`] → REST 响应。
pub(super) trait RestLaunchOutcome {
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
        }
    }
}
