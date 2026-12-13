//! MCP 参数结构体：TaskBinding 与协作（report / ask / answer / retry / send_to_worker / query）、
//! plan leader / worker 与 plan 查询。
use super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpGetTaskDispatchParams {
    /// TaskBinding ID returned by dispatch_task.
    #[serde(rename = "bindingId")]
    pub(super) binding_id: String,
}

// ============ TaskBinding MCP 参数 ============

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpCreateTaskBindingParams {
    /// 任务标题（简短描述）
    pub(super) title: String,
    /// 角色：task/leader/worker
    pub(super) role: Option<String>,
    /// 父任务 ID（worker 指向 leader）
    #[serde(rename = "parentId")]
    pub(super) parent_id: Option<String>,
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub(super) plan_path: Option<String>,
    /// 已归一化 Plan 文件路径
    #[serde(rename = "normalizedPlanPath")]
    pub(super) normalized_plan_path: Option<String>,
    /// 完整 prompt（可能比 title 长）
    pub(super) prompt: Option<String>,
    /// 关联终端会话 ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: Option<String>,
    /// Claude/Codex/OpenCode 可恢复会话 ID
    #[serde(rename = "resumeId")]
    pub(super) resume_id: Option<String>,
    /// UI pane ID（仅作快速定位缓存）
    #[serde(rename = "paneId")]
    pub(super) pane_id: Option<String>,
    /// UI tab ID（仅作快速定位缓存）
    #[serde(rename = "tabId")]
    pub(super) tab_id: Option<String>,
    /// 项目路径
    #[serde(rename = "projectPath")]
    pub(super) project_path: String,
    /// 工作空间名称
    #[serde(rename = "workspaceName")]
    pub(super) workspace_name: Option<String>,
    /// CLI 工具类型：claude/codex/gemini/opencode/cursor
    #[serde(rename = "cliTool")]
    pub(super) cli_tool: Option<String>,
    /// 附加元数据（小 JSON 对象）
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub(super) metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpUpdateTaskBindingParams {
    /// 任务 ID
    pub(super) id: String,
    /// 新标题
    pub(super) title: Option<String>,
    /// 新角色：task/leader/worker
    pub(super) role: Option<String>,
    /// 父任务 ID
    #[serde(rename = "parentId")]
    pub(super) parent_id: Option<String>,
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub(super) plan_path: Option<String>,
    /// 完整 prompt
    pub(super) prompt: Option<String>,
    /// 新状态：pending/running/waiting/completed/failed
    pub(super) status: Option<String>,
    /// 进度 0-100
    pub(super) progress: Option<i32>,
    /// 完成摘要
    #[serde(rename = "completionSummary")]
    pub(super) completion_summary: Option<String>,
    /// 关联终端会话 ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: Option<String>,
    /// Claude/Codex/OpenCode 可恢复会话 ID
    #[serde(rename = "resumeId")]
    pub(super) resume_id: Option<String>,
    /// UI pane ID
    #[serde(rename = "paneId")]
    pub(super) pane_id: Option<String>,
    /// UI tab ID
    #[serde(rename = "tabId")]
    pub(super) tab_id: Option<String>,
    /// 退出码
    #[serde(rename = "exitCode")]
    pub(super) exit_code: Option<i32>,
    /// 附加元数据（小 JSON 对象）
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub(super) metadata: Option<serde_json::Value>,
    /// 结构化结果（JSON）；派发时给了 resultSchema 则先校验，不通过不写入
    #[serde(default)]
    pub(super) result: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpDeleteTaskBindingParams {
    /// TaskBinding ID
    pub(super) id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpFindTaskBindingBySessionParams {
    /// 关联终端会话 ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpReportToLeaderParams {
    /// worker TaskBinding ID
    pub(super) worker_id: String,
    /// 可覆盖上报状态；默认使用 worker 当前状态
    pub(super) status: Option<String>,
    /// 可覆盖上报摘要；默认使用 worker.completion_summary
    pub(super) summary: Option<String>,
    /// 结构化结果（JSON）；有 resultSchema 时先校验，通过后存入并随汇报附上
    #[serde(default)]
    pub(super) result: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpAskLeaderParams {
    /// 要 leader 拍板的问题，写清背景
    pub(super) question: String,
    /// 可选项
    #[serde(default)]
    pub(super) options: Vec<String>,
    /// 你推荐哪个
    pub(super) recommended: Option<String>,
    /// 你的 TaskBinding ID（CC_PANES_TASK_BINDING_ID）；省略时按调用会话识别
    pub(super) worker_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpAnswerWorkerPermissionParams {
    /// [worker-permission] 里的 request
    pub(super) request_id: String,
    /// "allow" 或 "deny"
    pub(super) decision: String,
    /// 拒绝时告诉 worker 为什么、该怎么改
    pub(super) reason: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpRetryTaskParams {
    /// 失败的 worker TaskBinding ID（[worker-report] 里的 id）
    pub(super) binding_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpSendToWorkerParams {
    /// 目标 worker 的 PTY session ID；与 planId 二选一
    pub(super) worker_session_id: Option<String>,
    /// leader TaskBinding ID；向其全部已注册 worker 广播，与 workerSessionId 二选一
    pub(super) plan_id: Option<String>,
    /// leader 下发的单行或多行指令
    pub(super) message: String,
    /// true（默认）时粘贴后发送 CR；false 时仅放入输入框
    pub(super) submit: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpQueryTaskBindingsParams {
    /// 按状态过滤：pending/running/waiting/completed/failed
    pub(super) status: Option<String>,
    /// 按角色过滤：task/leader/worker
    pub(super) role: Option<String>,
    /// 按父任务 ID 过滤
    #[serde(rename = "parentId")]
    pub(super) parent_id: Option<String>,
    /// 按 Plan 文件路径过滤
    #[serde(rename = "planPath")]
    pub(super) plan_path: Option<String>,
    /// 按 pane ID 过滤
    #[serde(rename = "paneId")]
    pub(super) pane_id: Option<String>,
    /// 按 session ID 过滤
    #[serde(rename = "sessionId")]
    pub(super) session_id: Option<String>,
    /// 按 resume ID 过滤
    #[serde(rename = "resumeId")]
    pub(super) resume_id: Option<String>,
    /// 按项目路径过滤
    #[serde(rename = "projectPath")]
    pub(super) project_path: Option<String>,
    /// 按工作空间过滤
    #[serde(rename = "workspaceName")]
    pub(super) workspace_name: Option<String>,
    /// 搜索关键词
    pub(super) search: Option<String>,
    /// 返回数量上限（默认 50）
    pub(super) limit: Option<u32>,
    /// 紧凑模式：prompt 截断为前 200 字符并丢弃 metadata（issue #64-#2，默认 false）
    #[serde(default)]
    pub(super) compact: Option<bool>,
    /// 字段投影：只返回这些 camelCase 字段（id 恒保留），如 ["title","status","cliTool","updatedAt"]
    #[serde(default)]
    pub(super) fields: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpRegisterPlanLeaderParams {
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub(super) plan_path: String,
    /// 项目路径
    #[serde(rename = "projectPath")]
    pub(super) project_path: String,
    /// 标题
    pub(super) title: Option<String>,
    /// 完整 prompt
    pub(super) prompt: Option<String>,
    /// leader 的 PTY session ID；leaderKind=dsh 时可传空串
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
    /// pty（默认）或 dsh（从 dsh 会话调用时传）
    #[serde(rename = "leaderKind")]
    pub(super) leader_kind: Option<String>,
    /// leader 的 Claude/Codex/OpenCode resume ID
    #[serde(rename = "resumeId")]
    pub(super) resume_id: Option<String>,
    /// UI pane ID
    #[serde(rename = "paneId")]
    pub(super) pane_id: Option<String>,
    /// UI tab ID
    #[serde(rename = "tabId")]
    pub(super) tab_id: Option<String>,
    /// 工作空间名称
    #[serde(rename = "workspaceName")]
    pub(super) workspace_name: Option<String>,
    /// CLI 工具类型，默认 claude
    #[serde(rename = "cliTool")]
    pub(super) cli_tool: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub(super) metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpRegisterPlanWorkerParams {
    /// leader TaskBinding ID
    #[serde(rename = "leaderId")]
    pub(super) leader_id: Option<String>,
    /// Plan 文件路径（leaderId 不传时使用）
    #[serde(rename = "planPath")]
    pub(super) plan_path: Option<String>,
    /// worker 的 PTY session ID
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
    /// 项目路径
    #[serde(rename = "projectPath")]
    pub(super) project_path: String,
    /// 标题
    pub(super) title: Option<String>,
    /// 完整 prompt（可选，用于审计/重派）
    pub(super) prompt: Option<String>,
    /// worker 的 Claude/Codex/OpenCode resume ID
    #[serde(rename = "resumeId")]
    pub(super) resume_id: Option<String>,
    /// UI pane ID
    #[serde(rename = "paneId")]
    pub(super) pane_id: Option<String>,
    /// UI tab ID
    #[serde(rename = "tabId")]
    pub(super) tab_id: Option<String>,
    /// 工作空间名称
    #[serde(rename = "workspaceName")]
    pub(super) workspace_name: Option<String>,
    /// CLI 工具类型，默认 codex
    #[serde(rename = "cliTool")]
    pub(super) cli_tool: Option<String>,
    /// worker 类型：省略 = 实现 worker；"reviewer" = 评审员（可被 planreview 复用发现）
    #[serde(rename = "workerKind")]
    pub(super) worker_kind: Option<String>,
    #[serde(default)]
    #[schemars(schema_with = "notification_metadata_schema")]
    pub(super) metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpPlanCollaborationParams {
    /// leader TaskBinding ID
    #[serde(rename = "leaderId")]
    pub(super) leader_id: Option<String>,
    /// Plan 文件路径
    #[serde(rename = "planPath")]
    pub(super) plan_path: Option<String>,
    /// 是否返回 prompt/metadata/completionSummary
    pub(super) verbose: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpListRecentPlansParams {
    /// 项目路径（必填）
    #[serde(rename = "projectPath")]
    pub(super) project_path: String,
    /// 工作空间名（可选，若指定则按 workspace 召回；否则按 project）
    #[serde(rename = "workspaceName")]
    pub(super) workspace_name: Option<String>,
    /// 返回数量上限,默认 1
    pub(super) limit: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpSearchPlansParams {
    /// 项目路径（必填）
    #[serde(rename = "projectPath")]
    pub(super) project_path: String,
    /// 工作空间名（可选）
    #[serde(rename = "workspaceName")]
    pub(super) workspace_name: Option<String>,
    /// 关键词（在 intent/followups/tags 中模糊匹配）
    pub(super) keyword: String,
    /// 返回数量上限,默认 3
    pub(super) limit: Option<i64>,
    /// 当前会话 ID（用于热度统计的同 session 去重）
    #[serde(rename = "sessionId")]
    pub(super) session_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpSetPlanArchivedParams {
    /// Plan id
    pub(super) id: i64,
    /// true=归档（不再召回），false=恢复
    pub(super) archived: bool,
}
