//! REST 启动与查询（docs/121 1.10）：`/api/health`、`/api/launch-task`、`/api/projects`、
//! `/api/task-status/{task_id}` 及其请求 / 响应 DTO。
use super::*;

/// 启动任务请求
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchTaskRequest {
    pub project_path: String,
    /// 要注入的 prompt（任务描述）。resume 时可不传。
    pub prompt: Option<String>,
    pub provider_id: Option<String>,
    /// 供应商账号 ID。resume 时省略 = 沿用那次会话记下的账号；账号已删除则启动失败。
    #[serde(default)]
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    /// Real launch directory. Omitted dispatches use projectPath, not workspacePath.
    pub cwd: Option<String>,
    pub permission_mode: Option<String>,
    pub profile_id: Option<String>,
    pub provider_selection: Option<String>,
    pub workspace_name: Option<String>,
    pub workspace_path: Option<String>,
    /// 本次启动运行环境：local / wsl / ssh。未传时保持旧行为，使用 workspace.defaultEnvironment。
    #[serde(alias = "runtime", alias = "environment")]
    pub runtime_kind: Option<String>,
    pub title: Option<String>,
    /// 恢复指定 Claude 会话（传入 session UUID）
    pub resume_id: Option<String>,
    /// 指定目标面板 ID（可选，不指定则使用活跃面板。通过 list_panes 获取可用面板）
    pub pane_id: Option<String>,
    /// 指定目标布局 ID（可选，通过 list_panes 获取可用布局）
    pub layout_id: Option<String>,
    /// 指定目标布局名称（可选；前端不存在时会自动创建）
    pub layout_name: Option<String>,
    /// CLI 工具类型。支持所有已注册的内置 CLI，默认 `"claude"`。
    pub cli_tool: Option<String>,
    /// 新会话落位方式：`"beside"`（默认，调用者 pane 旁边分屏）| `"tab"`（调用者 pane 标签页）。
    pub placement: Option<String>,
}

/// 启动任务响应
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct LaunchTaskResponse {
    pub task_id: String,
    pub session_id: String,
    pub status: String,
    pub runtime_kind: String,
    pub runtime_source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// 这次启动实际用的供应商和账号（成对）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_account_id: Option<String>,
}

/// 项目信息
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub workspace_name: Option<String>,
}

/// 项目列表响应
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectsResponse {
    pub projects: Vec<ProjectInfo>,
}

// ============ REST API Handler ============

pub(super) async fn handle_health(State(state): State<AppState>) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "status": "ok",
            "service": "cc-panes-orchestrator",
            "pid": std::process::id(),
            "startedAt": state.started_at,
        })),
    )
}

pub(super) async fn handle_launch_task(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<LaunchTaskRequest>,
) -> impl IntoResponse {
    let is_resume = req.resume_id.is_some();
    let prompt_len = req.prompt.as_ref().map(|p| p.len()).unwrap_or(0);
    info!(project = %req.project_path, prompt_len, is_resume, "REST::launch_task");

    if !verify_token(&headers, &state.token.current()) {
        warn!("REST::launch_task unauthorized");
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    if !check_rate_limit(&state.last_request_times, RestEndpoint::LaunchTask) {
        warn!("REST::launch_task rate limit exceeded");
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    // 校验、建会话、记账与 launch 事件都在共享管线里；REST 没有调用方 launchId，父信息留空。
    match desktop_launch_service(&state)
        .launch(LaunchSpec::from_rest(req))
        .await
    {
        Ok(outcome) => (
            StatusCode::OK,
            Json(serde_json::json!(outcome.into_rest_response())),
        ),
        Err(error) => (
            error.rest_status(),
            Json(serde_json::json!(ApiError {
                error: error.rest_message()
            })),
        ),
    }
}

pub(super) async fn handle_list_projects(
    headers: HeaderMap,
    State(state): State<AppState>,
) -> impl IntoResponse {
    debug!("REST::list_projects");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    let mut project_infos: Vec<ProjectInfo> = Vec::new();
    let mut seen = HashSet::new();

    // DB 项目
    for p in state.project_service.list_projects().unwrap_or_default() {
        if !mark_project_path_seen(&mut seen, &p.path) {
            continue;
        }
        project_infos.push(ProjectInfo {
            id: p.id.to_string(),
            name: p.name.clone(),
            path: p.path.clone(),
            workspace_name: None,
        });
    }

    // 工作空间项目（去重）
    for ws in state
        .workspace_service
        .list_workspaces()
        .unwrap_or_default()
    {
        for p in &ws.projects {
            if !mark_project_path_seen(&mut seen, &p.path) {
                continue;
            }
            project_infos.push(ProjectInfo {
                id: p.id.clone(),
                name: p.alias.clone().unwrap_or_else(|| {
                    p.path
                        .split(['/', '\\'])
                        .next_back()
                        .unwrap_or(&p.path)
                        .to_string()
                }),
                path: p.path.clone(),
                workspace_name: Some(ws.name.clone()),
            });
        }
    }

    (
        StatusCode::OK,
        Json(serde_json::json!(ProjectsResponse {
            projects: project_infos
        })),
    )
}

pub(super) async fn handle_task_status(
    headers: HeaderMap,
    State(state): State<AppState>,
    AxumPath(task_id): AxumPath<String>,
) -> impl IntoResponse {
    debug!(task_id = %task_id, "REST::task_status");
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }

    let statuses = query_all_session_statuses(&state).await.ok();
    let mut tasks = state.tasks.lock().unwrap_or_else(|e| e.into_inner());
    match tasks.get_mut(&task_id) {
        Some(status) => {
            if let Some(statuses) = statuses.as_deref() {
                refresh_task_status(status, statuses);
            }
            (StatusCode::OK, Json(serde_json::json!(status)))
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!(ApiError {
                error: format!("Task '{}' not found", task_id)
            })),
        ),
    }
}
