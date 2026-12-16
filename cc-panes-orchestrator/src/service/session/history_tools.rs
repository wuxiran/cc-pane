//! 启动历史与会话恢复 MCP 工具（`history_tool_router`）：list_launch_history、
//! list_resume_sessions、list_claude_sessions。
use super::*;
use cc_panes_core::services::session_store::{self, ListQuery, StoredSession, WslListing};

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

/// 一条会话的返回形状。只带这个 CLI 真正区分的运行环境字段：
/// 不区分运行时的都不带，只有本机会话的只带 `runtimeKind`。
fn resume_session_json(
    cli_tool: &str,
    session: StoredSession,
    wsl_listing: WslListing,
    runtime_kind: &str,
    wsl_distro: Option<&str>,
) -> serde_json::Value {
    let mut item = serde_json::json!({
        "sessionId": session.id,
        "projectPath": session.project_path,
        "modifiedAt": session.modified_at,
        "description": session.description,
        "cliTool": cli_tool,
    });
    if wsl_listing != WslListing::Ignored {
        item["runtimeKind"] = serde_json::json!(runtime_kind);
    }
    if wsl_listing == WslListing::Supported {
        item["wslDistro"] = serde_json::json!(wsl_distro);
    }
    item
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

        let query = ListQuery {
            project_path: params.project_path.as_deref(),
            limit,
            wsl: runtime_kind == "wsl",
            wsl_distro: params.wsl_distro.as_deref(),
        };
        let (Ok(wsl_listing), Ok(result)) = (
            session_store::wsl_listing(cli_tool),
            session_store::list_sessions(cli_tool, query),
        ) else {
            return format!("错误: 不支持的 cliTool: {}", cli_tool);
        };

        match result {
            Ok(sessions) => {
                let items: Vec<serde_json::Value> = sessions
                    .into_iter()
                    .map(|session| {
                        resume_session_json(
                            cli_tool,
                            session,
                            wsl_listing,
                            runtime_kind,
                            params.wsl_distro.as_deref(),
                        )
                    })
                    .collect();
                serde_json::json!({ "sessions": items, "total": items.len() }).to_string()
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
        let result = if let Some(ref project_path) = params.project_path {
            cc_panes_core::services::claude_session_service::list_sessions(project_path, limit)
        } else {
            cc_panes_core::services::claude_session_service::list_all_sessions(limit)
        };

        match result {
            Ok(sessions) => {
                let items: Vec<serde_json::Value> = sessions
                    .into_iter()
                    .map(|s| {
                        serde_json::json!({
                            "sessionId": s.id,
                            "projectPath": s.project_path,
                            "modifiedAt": s.modified_at,
                            "description": s.description,
                        })
                    })
                    .collect();
                serde_json::json!({ "sessions": items, "total": items.len() }).to_string()
            }
            Err(e) => format!("错误: 查询 Claude 会话失败: {}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{resume_session_json, StoredSession, WslListing};
    use serde_json::json;

    #[test]
    fn runtime_fields_follow_how_the_cli_lists_wsl_sessions() {
        let item = |cli: &str, wsl_listing, runtime_kind: &str, distro| {
            let session = StoredSession {
                id: "s1".to_string(),
                project_path: "/p".to_string(),
                modified_at: 7,
                description: "d".to_string(),
            };
            resume_session_json(cli, session, wsl_listing, runtime_kind, distro)
        };
        assert_eq!(
            item("claude", WslListing::Ignored, "wsl", Some("Ubuntu")),
            json!({
                "sessionId": "s1", "projectPath": "/p", "modifiedAt": 7,
                "description": "d", "cliTool": "claude",
            })
        );
        assert_eq!(
            item("freehand", WslListing::Unsupported("x"), "local", None),
            json!({
                "sessionId": "s1", "projectPath": "/p", "modifiedAt": 7,
                "description": "d", "cliTool": "freehand", "runtimeKind": "local",
            })
        );
        assert_eq!(
            item("codex", WslListing::Supported, "wsl", Some("Ubuntu")),
            json!({
                "sessionId": "s1", "projectPath": "/p", "modifiedAt": 7,
                "description": "d", "cliTool": "codex",
                "runtimeKind": "wsl", "wslDistro": "Ubuntu",
            })
        );
        // 没指定发行版时字段仍在，值为 null。
        assert_eq!(
            item("codex", WslListing::Supported, "local", None)["wslDistro"],
            json!(null)
        );
        assert!(item("codex", WslListing::Supported, "local", None)
            .as_object()
            .unwrap()
            .contains_key("wslDistro"));
    }
}
