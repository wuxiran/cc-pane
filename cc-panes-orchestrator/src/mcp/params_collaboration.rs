//! MCP 参数结构体：TaskBinding 与协作（report / ask / answer / retry / send_to_worker / query）、
//! plan leader / worker 与 plan 查询。
use super::params_session::notification_metadata_schema;
use serde::Deserialize;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpGetTaskDispatchParams {
    /// TaskBinding ID returned by dispatch_task.
    #[serde(rename = "bindingId")]
    pub binding_id: String,
}

// ============ TaskBinding MCP 参数 ============

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpCreateTaskBindingParams {
    /// 任务标题（简短描述）
    pub title: String,
    /// 角色：task/leader/worker
    pub role: Option<String>,
    /// 父任务 ID（worker 指向 leader）
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub plan_path: Option<String>,
    /// 已归一化 Plan 文件路径
    #[serde(rename = "normalizedPlanPath")]
    pub normalized_plan_path: Option<String>,
    /// 完整 prompt（可能比 title 长）
    pub prompt: Option<String>,
    /// 关联终端会话 ID
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    /// Claude/Codex/OpenCode 可恢复会话 ID
    #[serde(rename = "resumeId")]
    pub resume_id: Option<String>,
    /// UI pane ID（仅作快速定位缓存）
    #[serde(rename = "paneId")]
    pub pane_id: Option<String>,
    /// UI tab ID（仅作快速定位缓存）
    #[serde(rename = "tabId")]
    pub tab_id: Option<String>,
    /// 项目路径
    #[serde(rename = "projectPath")]
    pub project_path: String,
    /// 工作空间名称
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// CLI 工具类型：claude/codex/gemini/opencode/cursor
    #[serde(rename = "cliTool")]
    pub cli_tool: Option<String>,
    /// 附加元数据（小 JSON 对象）
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpUpdateTaskBindingParams {
    /// 任务 ID
    pub id: String,
    /// 新标题
    pub title: Option<String>,
    /// 新角色：task/leader/worker
    pub role: Option<String>,
    /// 父任务 ID
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub plan_path: Option<String>,
    /// 完整 prompt
    pub prompt: Option<String>,
    /// 新状态：pending/running/waiting/completed/failed
    pub status: Option<String>,
    /// 进度 0-100
    pub progress: Option<i32>,
    /// 完成摘要
    #[serde(rename = "completionSummary")]
    pub completion_summary: Option<String>,
    /// 关联终端会话 ID
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    /// Claude/Codex/OpenCode 可恢复会话 ID
    #[serde(rename = "resumeId")]
    pub resume_id: Option<String>,
    /// UI pane ID
    #[serde(rename = "paneId")]
    pub pane_id: Option<String>,
    /// UI tab ID
    #[serde(rename = "tabId")]
    pub tab_id: Option<String>,
    /// 退出码
    #[serde(rename = "exitCode")]
    pub exit_code: Option<i32>,
    /// 附加元数据（小 JSON 对象）
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub metadata: Option<serde_json::Value>,
    /// 结构化结果（JSON）；派发时给了 resultSchema 则先校验，不通过不写入
    #[serde(default)]
    pub result: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpDeleteTaskBindingParams {
    /// TaskBinding ID
    pub id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpFindTaskBindingBySessionParams {
    /// 关联终端会话 ID
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryIntent {
    Question,
    Inform,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpReportToLeaderParams {
    /// question 提交并唤醒；inform 仅进入收件箱。省略沿用原行为。
    pub intent: Option<DeliveryIntent>,
    /// worker TaskBinding ID
    pub worker_id: String,
    /// 可覆盖上报状态；默认使用 worker 当前状态
    pub status: Option<String>,
    /// 可覆盖上报摘要；默认使用 worker.completion_summary
    pub summary: Option<String>,
    /// 结构化结果（JSON）；有 resultSchema 时先校验，通过后存入并随汇报附上
    #[serde(default)]
    pub result: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAskLeaderParams {
    /// question 提交并唤醒；inform 仅进入收件箱。省略沿用原行为。
    pub intent: Option<DeliveryIntent>,
    /// 要 leader 拍板的问题，写清背景
    pub question: String,
    /// 可选项
    #[serde(default)]
    pub options: Vec<String>,
    /// 你推荐哪个
    pub recommended: Option<String>,
    /// 你的 TaskBinding ID（CC_PANES_TASK_BINDING_ID）；省略时按调用会话识别
    pub worker_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpAnswerWorkerPermissionParams {
    /// [worker-permission] 里的 request
    pub request_id: String,
    /// "allow" 或 "deny"
    pub decision: String,
    /// 拒绝时告诉 worker 为什么、该怎么改
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpRetryTaskParams {
    /// 失败的 worker TaskBinding ID（[worker-report] 里的 id）
    pub binding_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct McpSendToWorkerParams {
    /// question 提交并唤醒；inform 仅进入收件箱。省略沿用原行为。
    pub intent: Option<DeliveryIntent>,
    /// 目标 worker 的 PTY session ID；与 planId 二选一
    pub worker_session_id: Option<String>,
    /// leader TaskBinding ID；向其全部已注册 worker 广播，与 workerSessionId 二选一
    pub plan_id: Option<String>,
    /// leader 下发的单行或多行指令
    pub message: String,
    /// true（默认）时粘贴后发送 CR；false 时仅放入输入框
    pub submit: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpQueryTaskBindingsParams {
    /// 按状态过滤：pending/running/waiting/completed/failed
    pub status: Option<String>,
    /// 按角色过滤：task/leader/worker
    pub role: Option<String>,
    /// 按父任务 ID 过滤
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    /// 按 Plan 文件路径过滤
    #[serde(rename = "planPath")]
    pub plan_path: Option<String>,
    /// 按 pane ID 过滤
    #[serde(rename = "paneId")]
    pub pane_id: Option<String>,
    /// 按 session ID 过滤
    #[serde(rename = "sessionId")]
    pub session_id: Option<String>,
    /// 按 resume ID 过滤
    #[serde(rename = "resumeId")]
    pub resume_id: Option<String>,
    /// 按项目路径过滤
    #[serde(rename = "projectPath")]
    pub project_path: Option<String>,
    /// 按工作空间过滤
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// 搜索关键词
    pub search: Option<String>,
    /// 返回数量上限（默认 50）
    pub limit: Option<u32>,
    /// 紧凑模式：prompt 截断为前 200 字符并丢弃 metadata（issue #64-#2，默认 false）
    #[serde(default)]
    pub compact: Option<bool>,
    /// 字段投影：只返回这些 camelCase 字段（id 恒保留），如 ["title","status","cliTool","updatedAt"]
    #[serde(default)]
    pub fields: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpRegisterPlanLeaderParams {
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub plan_path: String,
    /// 项目路径
    #[serde(rename = "projectPath")]
    pub project_path: String,
    /// 标题
    pub title: Option<String>,
    /// 完整 prompt
    pub prompt: Option<String>,
    /// leader 的 PTY session ID；leaderKind=dsh 时可传空串
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// pty（默认）或 dsh（从 dsh 会话调用时传）
    #[serde(rename = "leaderKind")]
    pub leader_kind: Option<String>,
    /// leader 的 Claude/Codex/OpenCode resume ID
    #[serde(rename = "resumeId")]
    pub resume_id: Option<String>,
    /// UI pane ID
    #[serde(rename = "paneId")]
    pub pane_id: Option<String>,
    /// UI tab ID
    #[serde(rename = "tabId")]
    pub tab_id: Option<String>,
    /// 工作空间名称
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// CLI 工具类型，默认 claude
    #[serde(rename = "cliTool")]
    pub cli_tool: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpRegisterPlanWorkerParams {
    /// leader TaskBinding ID
    #[serde(rename = "leaderId")]
    pub leader_id: Option<String>,
    /// Plan 文件路径（leaderId 不传时使用）
    #[serde(rename = "planPath")]
    pub plan_path: Option<String>,
    /// worker 的 PTY session ID
    #[serde(rename = "sessionId")]
    pub session_id: String,
    /// 项目路径
    #[serde(rename = "projectPath")]
    pub project_path: String,
    /// 标题
    pub title: Option<String>,
    /// 完整 prompt（可选，用于审计/重派）
    pub prompt: Option<String>,
    /// worker 的 Claude/Codex/OpenCode resume ID
    #[serde(rename = "resumeId")]
    pub resume_id: Option<String>,
    /// UI pane ID
    #[serde(rename = "paneId")]
    pub pane_id: Option<String>,
    /// UI tab ID
    #[serde(rename = "tabId")]
    pub tab_id: Option<String>,
    /// 工作空间名称
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// CLI 工具类型，默认 codex
    #[serde(rename = "cliTool")]
    pub cli_tool: Option<String>,
    /// worker 类型：省略 = 实现 worker；"reviewer" = 评审员（可被 planreview 复用发现）
    #[serde(rename = "workerKind")]
    pub worker_kind: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpPlanCollaborationParams {
    /// leader TaskBinding ID
    #[serde(rename = "leaderId")]
    pub leader_id: Option<String>,
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub plan_path: Option<String>,
    /// 是否返回 prompt/metadata/completionSummary
    pub verbose: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpListRecentPlansParams {
    /// 项目路径（必填）
    #[serde(rename = "projectPath")]
    pub project_path: String,
    /// 工作空间名（可选，若指定则按 workspace 召回；否则按 project）
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// 返回数量上限,默认 1
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpSearchPlansParams {
    /// 项目路径（必填）
    #[serde(rename = "projectPath")]
    pub project_path: String,
    /// 工作空间名（可选）
    #[serde(rename = "workspaceName")]
    pub workspace_name: Option<String>,
    /// 关键词（在 intent/followups/tags 中模糊匹配）
    pub keyword: String,
    /// 返回数量上限,默认 3
    pub limit: Option<i64>,
    /// 当前会话 ID（用于热度统计的同 session 去重）
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct McpSetPlanArchivedParams {
    /// Plan id
    pub id: i64,
    /// true=归档（不再召回），false=恢复
    pub archived: bool,
}
