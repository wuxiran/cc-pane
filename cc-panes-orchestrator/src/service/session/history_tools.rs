//! 启动历史与会话恢复 MCP 工具（`history_tool_router`）：list_launch_history、
//! list_resume_sessions、list_claude_sessions。
use super::*;
use cc_panes_core::services::cli_sessions::{
    session_lister, ListRuntime, SessionListItem, SessionListQuery,
};

fn resume_session_json(session: SessionListItem) -> serde_json::Value {
    serde_json::json!({
        "sessionId": session.id,
        "projectPath": session.project_path,
        "modifiedAt": session.modified_at,
        "description": session.description,
    })
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpListLaunchHistoryParams {
    /// 按项目路径筛选（可选）
    #[serde(rename = "projectPath")]
    project_path: Option<String>,
    /// 返回数量上限（默认 20）
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpListClaudeSessionsParams {
    /// 项目路径（可选，不传则返回所有项目的会话）
    #[serde(rename = "projectPath")]
    project_path: Option<String>,
    /// 返回数量上限（默认 20）
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct McpListResumeSessionsParams {
    /// CLI 工具类型：`"claude"` | `"codex"` | `"opencode"` | `"cursor"` | `"freehand"`（仅本机），默认 `"claude"`
    #[serde(rename = "cliTool")]
    cli_tool: Option<String>,
    /// 运行环境：`"local"` | `"wsl"`，默认 `"local"`
    #[serde(rename = "runtimeKind")]
    runtime_kind: Option<String>,
    /// WSL distro 名称（可选，不传则使用默认 distro）
    #[serde(rename = "wslDistro")]
    wsl_distro: Option<String>,
    /// 项目路径（可选，不传则返回所有项目的会话）
    #[serde(rename = "projectPath")]
    project_path: Option<String>,
    /// 返回数量上限（默认 20）
    limit: Option<usize>,
}

#[tool_router(router = history_tool_router, vis = "pub")]
impl McpToolHandler {
    // ============ Launch History / Resume Sessions Tools ============

    /// CC-Panes 启动历史：resumeSessionId / cliTool / runtimeKind / lastPrompt，用于 launch_task 恢复。
    #[tool]
    async fn list_launch_history(
        &self,
        Parameters(params): Parameters<McpListLaunchHistoryParams>,
    ) -> String {
        let limit = params.limit.unwrap_or(20).min(100);
        debug!(limit, project_path = ?params.project_path, "mcp::list_launch_history");

        let result = if let Some(ref project_path) = params.project_path {
            self.state
                .launch_history_service
                .list_by_project(project_path, limit)
        } else {
            self.state.launch_history_service.list(limit)
        };

        match result {
            Ok(records) => {
                let items: Vec<serde_json::Value> = records
                    .into_iter()
                    .map(|r| {
                        serde_json::json!({
                            "id": r.id,
                            "projectId": r.project_id,
                            "projectName": r.project_name,
                            "projectPath": r.project_path,
                            "launchedAt": r.launched_at,
                            "snapshot": self.state.launch_history_service.launch_snapshot(&r.project_id)
                                .unwrap_or_else(|error|{warn!(%error,"launch snapshot unavailable");None}),
                            "resumeSessionId": r.resume_session_id,
                            "cliTool": r.cli_tool,
                            "runtimeKind": r.runtime_kind,
                            "wslDistro": r.wsl_distro,
                            "lastPrompt": r.last_prompt,
                            "workspaceName": r.workspace_name,
                        })
                    })
                    .collect();
                serde_json::json!({ "records": items, "total": items.len() }).to_string()
            }
            Err(e) => format!("错误: 查询启动历史失败: {}", e),
        }
    }

    /// 某个 CLI 的历史会话（sessionId 可作 launch_task resumeId）。
    #[tool]
    async fn list_resume_sessions(
        &self,
        Parameters(params): Parameters<McpListResumeSessionsParams>,
    ) -> String {
        let cli_tool = params.cli_tool.as_deref().unwrap_or("claude");
        let runtime_kind = params.runtime_kind.as_deref().unwrap_or("local");
        debug!(cli_tool, runtime_kind, project_path = ?params.project_path, "mcp::list_resume_sessions");
        let limit = params.limit.unwrap_or(20).min(100);

        let query = SessionListQuery {
            project_path: params.project_path.as_deref(),
            limit,
            runtime: match runtime_kind {
                "wsl" => ListRuntime::Wsl {
                    distro: params.wsl_distro.as_deref(),
                },
                _ => ListRuntime::Local,
            },
        };
        let result = match session_lister(cli_tool) {
            Some(lister) => {
                let fields = lister.runtime_fields();
                lister.list(&query).map(|items| {
                    items
                        .into_iter()
                        .map(|item| {
                            let mut value = resume_session_json(item);
                            value["cliTool"] = cli_tool.into();
                            if fields.runtime_kind {
                                value["runtimeKind"] = runtime_kind.into();
                            }
                            if fields.wsl_distro {
                                value["wslDistro"] = params.wsl_distro.clone().into();
                            }
                            value
                        })
                        .collect::<Vec<_>>()
                })
            }
            None => Err(format!("错误: 不支持的 cliTool: {}", cli_tool)),
        };

        match result {
            Ok(sessions) => {
                serde_json::json!({ "sessions": sessions, "total": sessions.len() }).to_string()
            }
            Err(error) => error,
        }
    }

    /// 查询 Claude Code 历史会话列表（从 ~/.claude/projects/ 读取）。
    /// 返回 sessionId（可用作 launch_task 的 resumeId）、description、modifiedAt。
    #[tool]
    async fn list_claude_sessions(
        &self,
        Parameters(params): Parameters<McpListClaudeSessionsParams>,
    ) -> String {
        debug!(project_path = ?params.project_path, "mcp::list_claude_sessions");

        let limit = params.limit.unwrap_or(20).min(100);
        let query = SessionListQuery {
            project_path: params.project_path.as_deref(),
            limit,
            runtime: ListRuntime::Local,
        };
        let result = session_lister("claude")
            .ok_or_else(|| "unsupported".to_string())
            .and_then(|lister| lister.list(&query));

        match result {
            Ok(sessions) => {
                let items: Vec<serde_json::Value> =
                    sessions.into_iter().map(resume_session_json).collect();
                serde_json::json!({ "sessions": items, "total": items.len() }).to_string()
            }
            Err(e) => format!("错误: 查询 Claude 会话失败: {}", e),
        }
    }
}
