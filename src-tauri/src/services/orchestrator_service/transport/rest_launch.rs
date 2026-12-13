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
    Json(mut req): Json<LaunchTaskRequest>,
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

    // 参数校验：prompt 和 resumeId 互斥，必须且只能提供其一
    if req.prompt.is_some() && req.resume_id.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: "Cannot provide both 'prompt' and 'resumeId'".to_string()
            })),
        );
    }
    if req.prompt.is_none() && req.resume_id.is_none() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: "Must provide either 'prompt' or 'resumeId'".to_string()
            })),
        );
    }
    if req
        .prompt
        .as_deref()
        .is_some_and(|prompt| prompt.trim().is_empty())
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: "'prompt' cannot be empty".to_string()
            })),
        );
    }
    if let Some(resume_id) = req.resume_id.as_mut() {
        *resume_id = resume_id.trim().to_string();
    }
    if req
        .resume_id
        .as_deref()
        .is_some_and(|resume_id| resume_id.trim().is_empty())
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: "'resumeId' cannot be empty".to_string()
            })),
        );
    }

    // 白名单校验（DB 项目 + 工作空间项目）
    if !is_project_registered(&state, &req.project_path) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: format!("Project path '{}' is not registered", req.project_path)
            })),
        );
    }

    let task_id = uuid::Uuid::new_v4().to_string();
    let project_id = format!("orch-{}", uuid::Uuid::new_v4());

    // 解析 CLI 工具类型
    let cli_tool = match parse_launch_cli_tool(
        state.local_terminal_service.cli_registry(),
        req.cli_tool.as_deref(),
    ) {
        Ok(tool) => tool,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError { error })),
            );
        }
    };
    let requested_cli_tool = req.cli_tool.as_ref().map(|_| cli_tool.as_id().to_string());
    let provider_selection = match parse_provider_selection(req.provider_selection.as_deref()) {
        Ok(selection) => selection,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError { error })),
            );
        }
    };
    // resume 回到那次会话记下的账号（调用方没点名时）；账号已删除由解析层报错，不兜底。
    replay_account::replay_recorded_account(
        &state.launch_history_service,
        req.resume_id.as_deref(),
        provider_selection,
        &mut req.provider_id,
        &mut req.provider_account_id,
    );

    let project_context = resolve_project_launch_context(
        &req.project_path,
        req.workspace_name.as_deref(),
        req.profile_id.as_deref(),
        &state.workspace_service,
    );
    let workspace_name = project_context.workspace_name.clone();
    let workspace_path = req
        .workspace_path
        .clone()
        .or_else(|| project_context.workspace_path.clone());
    let yolo_mode = match dispatch_permission_yolo_mode(req.permission_mode.as_deref()) {
        Ok(mode) => mode,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError { error })),
            )
        }
    };

    let prompt_delivery = prepare_launch_prompt(
        &req.project_path,
        &task_id,
        if is_resume { None } else { req.prompt },
        state.terminal_backend.kind(),
    );
    let runtime = match resolve_launch_runtime(
        &req.project_path,
        workspace_name.as_deref(),
        Some(cli_tool.as_id()),
        req.runtime_kind.as_deref(),
        req.resume_id.as_deref(),
        &state,
    ) {
        Ok(runtime) => runtime,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError { error })),
            );
        }
    };

    let launch_cwd =
        match resolve_runtime_launch_cwd(&req.project_path, req.cwd.as_deref(), &runtime) {
            Ok(cwd) => cwd,
            Err(error) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!(ApiError { error })),
                )
            }
        };

    let launch_profile_id = match resolve_orchestrator_launch_profile(
        &state.launch_profile_service,
        project_context.launch_profile_id.as_deref(),
        cli_tool.as_id(),
        runtime.kind.as_str(),
        yolo_mode,
        state
            .settings_service
            .get_settings()
            .orchestrator
            .allow_mcp_yolo_profiles,
    ) {
        Ok(profile) => profile,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!(ApiError { error })),
            )
        }
    };

    // 预分配出生锚点：PTY 建在前端决定落点**之前**，若不在此处指定，凭证里的
    // 锚点就会是 NULL，该会话此后永远无法被自动接管（凭证不可改写）。这两个 id
    // 随下方 launch 事件下发，前端原样采用，因此是可核对的真实数据。
    let birth_anchors = mint_birth_anchors();
    let mut create_request = CoreCreateSessionRequest {
        // 必须带 launch_id：TerminalService 用它写 `CC_PANES_LAUNCH_ID` 并附在
        // resume 事件的 launchId 上。留 None 会让 bind_resume_id 拿到 launch_id=None、
        // 找不到 launch_history 行，这条会话此后永远无法 resume（ctl / 外部客户端
        // 走的正是本路径）。
        launch_id: Some(project_id.clone()),
        project_path: req.project_path.clone(),
        launch_cwd: Some(launch_cwd.clone()),
        cols: 120,
        rows: 30,
        workspace_name: None,
        provider_id: req.provider_id.clone(),
        provider_account_id: req.provider_account_id.clone(),
        model_id: req.model_id.clone(),
        provider_selection,
        launch_profile_id: None,
        workspace_path: req.workspace_path.clone(),
        workspace_snapshot_id: None,
        // layout 由前端按「显式 layoutId > layoutName > 父会话所在布局 > 工作空间
        // 绑定 > 当前布局」解析，后端此刻无从得知；它也是唯一会合法移动的一维，
        // 本就不属于出生事实，故留空。
        origin_layout_id: None,
        origin_tab_id: Some(birth_anchors.tab_id.clone()),
        origin_terminal_pane_id: Some(birth_anchors.terminal_pane_id.clone()),
        expected_saved_session_id: None,
        launch_claude: cli_tool != CliTool::None,
        cli_tool,
        resume_id: req.resume_id.clone(),
        skip_mcp: false,
        append_system_prompt: None,
        initial_prompt: prompt_delivery.initial_prompt,
        yolo_mode,
        adapter_options: None,
        extra_env: None,
        ssh: runtime.ssh.clone(),
        wsl: runtime.wsl.clone(),
    };
    apply_project_launch_context_to_request(&mut create_request, &project_context);
    create_request.launch_profile_id = launch_profile_id.clone();
    let (session_id, resolved_model_id, resolved_provider) = match create_launch_session(
        state.terminal_backend.clone(),
        Some(state.session_restore_service.clone()),
        state.session_creator.clone(),
        create_request,
        prompt_delivery.deferred_prompt,
        PASTE_READY_WAIT_TIMEOUT,
    )
    .await
    {
        Ok((sid, resolved_model_id, resolved_provider)) => {
            info!(session_id = %sid, "REST::launch_task session created");
            (sid, resolved_model_id, resolved_provider)
        }
        Err(e) => {
            error!(project = %req.project_path, err = %e, "REST::launch_task failed to create session");
            let runtime_notice = runtime
                .notice
                .as_deref()
                .map(|notice| format!("{} ", notice))
                .unwrap_or_default();
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!(ApiError {
                    error: format!("Failed to create session: {}{}", runtime_notice, e)
                })),
            );
        }
    };

    if let Err(error) = state
        .history_watch_manager
        .on_session_created(&session_id, &req.project_path)
    {
        warn!(session_id = %session_id, err = %error, "REST::launch_task failed to start local history watcher");
    }

    // launch_history 回写（含已知 resume id 直落 + 失败降级说明），见 rest_launch_history。
    let degraded_notice = crate::services::rest_launch_history::record_rest_launch(
        &state.launch_history_service,
        crate::services::rest_launch_history::RestLaunchRecord {
            project_id: &project_id,
            project_path: &req.project_path,
            launch_cwd: Some(&launch_cwd),
            session_id: &session_id,
            cli_tool: cli_tool.as_id(),
            runtime_kind: runtime.kind.as_str(),
            wsl_distro: runtime.wsl.as_ref().and_then(|wsl| wsl.distro.as_deref()),
            workspace_name: workspace_name.as_deref(),
            workspace_path: workspace_path.as_deref(),
            provider_id: resolved_provider.provider_id.as_deref(),
            provider_account_id: resolved_provider.account_id.as_deref(),
            model_id: resolved_model_id.as_deref(),
            provider_selection: req.provider_selection.as_deref(),
            launch_profile_id: launch_profile_id.as_deref(),
            resume_id: req.resume_id.as_deref(),
        },
    );

    {
        let mut tasks = state.tasks.lock().unwrap_or_else(|e| e.into_inner());
        cleanup_stale_tasks(&mut tasks);
        tasks.insert(
            task_id.clone(),
            TaskStatus {
                task_id: task_id.clone(),
                session_id: session_id.clone(),
                status: "launching".to_string(),
                error: None,
                created_at: std::time::Instant::now(),
            },
        );
    }

    let event = OrchestratorLaunchEvent {
        task_id: task_id.clone(),
        session_id: session_id.clone(),
        project_path: req.project_path.clone(),
        launch_cwd: Some(launch_cwd),
        project_id,
        workspace_name,
        provider_id: resolved_provider.provider_id.clone(),
        provider_account_id: resolved_provider.account_id.clone(),
        model_id: resolved_model_id,
        provider_selection: req.provider_selection.clone(),
        launch_profile_id: launch_profile_id.clone(),
        workspace_path,
        title: req.title.clone(),
        resume_id: req.resume_id.clone(),
        pane_id: req.pane_id.clone(),
        layout_id: req.layout_id.clone(),
        layout_name: req.layout_name.clone(),
        tab_id: Some(birth_anchors.tab_id),
        terminal_pane_id: Some(birth_anchors.terminal_pane_id),
        cli_tool: requested_cli_tool,
        runtime_kind: runtime.kind.as_str().to_string(),
        runtime_source: runtime.source.to_string(),
        notice: runtime.notice.clone(),
        wsl: runtime.wsl.clone(),
        ssh: runtime.ssh.clone(),
        placement: req.placement.clone(),
        // REST `/api/launch-task` 没有 caller launchId 上下文（直接由 GUI/外部
        // 客户端发起），父信息留空 → 顶层编号。
        parent_session_id: None,
    };
    let _ = state.ui.announce_launch(&event);

    let notice =
        crate::services::rest_launch_history::merge_notice(runtime.notice, degraded_notice);
    let response = LaunchTaskResponse {
        task_id,
        session_id,
        status: "launching".to_string(),
        runtime_kind: runtime.kind.as_str().to_string(),
        runtime_source: runtime.source.to_string(),
        launch_profile_id,
        notice,
        provider_id: resolved_provider.provider_id,
        provider_account_id: resolved_provider.account_id,
    };

    (StatusCode::OK, Json(serde_json::json!(response)))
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
