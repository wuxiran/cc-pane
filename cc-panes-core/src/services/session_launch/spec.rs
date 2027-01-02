//! 统一启动管线的输入输出（docs/121 2.8）：入口标记 [`LaunchSurface`]、两个入口参数的并集
//! [`LaunchSpec`]，以及按入口分别渲染的 [`LaunchError`] / [`LaunchOutcome`]。管线本身见
//! [`service`](super::service)。
use super::*;

/// 启动请求从哪个入口进来。2.8b 起只决定日志标签；错误与响应按入口渲染由调用方选择
/// `rest_message` / `mcp_message`、`mcp_json` / REST 转换。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchSurface {
    Rest,
    Mcp,
}

impl LaunchSurface {
    pub fn log_tag(self) -> &'static str {
        match self {
            LaunchSurface::Rest => "REST::launch_task",
            LaunchSurface::Mcp => "mcp::launch_task",
        }
    }
}

/// 一次启动的输入：两个入口参数的并集。只属于一侧的字段在另一侧恒为空 / false。
pub struct LaunchSpec {
    pub surface: LaunchSurface,
    pub project_path: String,
    pub prompt: Option<String>,
    pub resume_id: Option<String>,
    pub provider_id: Option<String>,
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    pub cwd: Option<String>,
    pub permission_mode: Option<String>,
    pub profile_id: Option<String>,
    pub provider_selection: Option<String>,
    pub workspace_name: Option<String>,
    pub runtime_kind: Option<String>,
    pub title: Option<String>,
    pub pane_id: Option<String>,
    pub layout_id: Option<String>,
    pub layout_name: Option<String>,
    pub cli_tool: Option<String>,
    pub placement: Option<String>,
    /// REST only：调用方指定的工作空间根，优先于工作空间解析结果。
    pub workspace_path: Option<String>,
    /// MCP only：要分叉的源会话。
    pub fork_session_id: Option<String>,
    /// MCP 内部（cursor bridge）：允许 resume 同时带 prompt。
    pub allow_resume_with_prompt: bool,
    /// MCP 内部（cursor bridge / fork）：适配器选项。
    pub adapter_options: Option<HashMap<String, serde_json::Value>>,
    /// MCP 内部（dispatch_task）：已建好的持久化 TaskBinding 与派发任务 id。
    pub dispatch_binding_id: Option<String>,
    pub dispatch_task_id: Option<String>,
    /// MCP only：调用方 MCP URL 上的 `?launchId=`，用来推导父会话。
    pub caller_launch_id: Option<String>,
    /// MCP 内部（workflow 派发）：派发宿主在 claim 时捕获的租约 fence。管线在建会话前后
    /// 各查一次（docs/123 §5.6，S4）；None = 不做 fencing（其它所有启动）。
    pub launch_fence: Option<LaunchFence>,
}

impl LaunchSpec {
    /// resume / fork 的源会话 id：回放账号与解析运行时都用它。
    pub fn source_session_id(&self) -> Option<&str> {
        self.resume_id
            .as_deref()
            .or(self.fork_session_id.as_deref())
    }
}

/// 启动失败。文本按入口分别渲染，保持合并前的原文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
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
    /// 租约已不属于派发这次启动的宿主（S4，只在 `leaseEnforce` 打开时出现）。
    /// `kill_error`：后检失败后关会话出错（会话可能还活着）。
    Fenced {
        stage: FenceStage,
        /// The lease epoch this launch was dispatched under.
        epoch: i64,
        reason: String,
        session_id: Option<String>,
        kill_error: Option<String>,
    },
}

impl LaunchError {
    fn runtime_notice_prefix(runtime_notice: &Option<String>) -> String {
        runtime_notice
            .as_deref()
            .map(|notice| format!("{} ", notice))
            .unwrap_or_default()
    }

    /// 两个入口共用的 fenced 说明，带 [`LAUNCH_FENCED_MARKER`]（或 kill 失败时的
    /// [`LAUNCH_FENCED_UNCLEAN_MARKER`]）：派发绑定的 `completion_summary` 就是这段文本，
    /// Shared 恢复靠标记判断「确定没有会话活着」。
    fn fenced_detail(
        stage: &FenceStage,
        epoch: i64,
        reason: &str,
        session_id: &Option<String>,
        kill_error: &Option<String>,
    ) -> String {
        match (session_id, kill_error) {
            (Some(session), Some(error)) => format!(
                "{LAUNCH_FENCED_UNCLEAN_MARKER} epoch={epoch} launch fenced {}: {reason}; session {session} not confirmed dead: {error}",
                stage.as_str()
            ),
            (Some(session), None) => format!(
                "{}launch fenced {}: {reason}; session {session} killed and exited",
                launch_fenced_head(epoch),
                stage.as_str()
            ),
            (None, _) => format!(
                "{}launch fenced {}: {reason}; no session created",
                launch_fenced_head(epoch),
                stage.as_str()
            ),
        }
    }

    pub fn rest_status(&self) -> StatusCode {
        match self {
            LaunchError::CreateSession { .. } => StatusCode::INTERNAL_SERVER_ERROR,
            LaunchError::Fenced { .. } => StatusCode::CONFLICT,
            _ => StatusCode::BAD_REQUEST,
        }
    }

    /// REST `ApiError.error`。fork 三种在 REST 上不可达（REST 没有 forkSessionId），
    /// 文本只为穷尽匹配。
    pub fn rest_message(&self) -> String {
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
            LaunchError::Fenced {
                stage,
                epoch,
                reason,
                session_id,
                kill_error,
            } => Self::fenced_detail(stage, *epoch, reason, session_id, kill_error),
        }
    }

    /// MCP 工具返回的错误文本。
    pub fn mcp_message(&self) -> String {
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
            LaunchError::Fenced {
                stage,
                epoch,
                reason,
                session_id,
                kill_error,
            } => format!(
                "错误: {}",
                Self::fenced_detail(stage, *epoch, reason, session_id, kill_error)
            ),
        }
    }
}

/// 启动成功的结果；两个入口各自挑字段渲染。
#[derive(Debug, Clone)]
pub struct LaunchOutcome {
    pub task_id: String,
    pub session_id: String,
    pub launch_id: String,
    pub runtime_kind: &'static str,
    pub runtime_source: &'static str,
    pub launch_profile_id: Option<String>,
    /// 运行时提示，并上 launch_history 落库失败的降级说明（两个入口相同）。
    pub notice: Option<String>,
    pub provider_id: Option<String>,
    pub provider_account_id: Option<String>,
    /// 适配器的非致命启动提示：请求的模型 / 推理强度没有原样生效（降档、冲突、不支持）、
    /// 这次没注入 MCP 等。启动方据此得知实际跑的不是它要的，不静默回落。
    pub launch_warnings: Vec<String>,
}

impl LaunchOutcome {
    /// MCP 回执：带 `launchId`，启动档叫 `profileId`，空的可选字段显式 null。
    pub fn mcp_json(&self) -> String {
        let mut value = serde_json::json!({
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
        });
        if !self.launch_warnings.is_empty() {
            value["launchWarnings"] = serde_json::json!(self.launch_warnings);
        }
        value.to_string()
    }
}
