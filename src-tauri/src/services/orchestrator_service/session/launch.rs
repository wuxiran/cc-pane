//! 启动 CLI 会话（docs/121 1.14）：launch_task 工具、父会话推导与 tasks 表登记、
//! 建会话（带截止时间与晚到回收）和智能提交。
use super::*;

pub(super) fn parse_provider_selection(
    provider_selection: Option<&str>,
) -> std::result::Result<LaunchProviderSelection, String> {
    match provider_selection.unwrap_or("inherit") {
        "inherit" => Ok(LaunchProviderSelection::Inherit),
        "explicit" => Ok(LaunchProviderSelection::Explicit),
        "none" => Ok(LaunchProviderSelection::None),
        other => Err(format!("Unknown providerSelection '{}'", other)),
    }
}

impl McpToolHandler {
    /// 推导 parent_session_id：当前 MCP 调用是否来自某个已知 CLI 实例。
    /// caller_launch_id 由 URL query 注入；外部 Claude Code 或 REST 直连时为
    /// None，结果落到顶层。launch_task 与 open_terminal_tab 共用。
    pub(super) fn resolve_parent_session_from_caller(
        &self,
        caller_launch_id: Option<String>,
    ) -> Option<String> {
        let caller_launch_id = caller_launch_id?;
        // daemon 模式下会话建在 daemon 进程，必须走 backend 反查；失败再退回
        // launch_history DB（跨进程持久，但异步 backfill 可能尚未落库）。
        if let Some(session_id) = self
            .state
            .terminal_backend
            .backend()
            .find_session_id_by_launch_id(&caller_launch_id)
            .ok()
            .flatten()
        {
            return Some(session_id);
        }

        match self
            .state
            .launch_history_service
            .find_by_launch_id(&caller_launch_id)
        {
            Ok(Some(rec)) => rec.pty_session_id,
            Ok(None) => {
                debug!(
                    caller_launch_id = %caller_launch_id,
                    "mcp::launch: caller launch_id has no live session or history record yet"
                );
                None
            }
            Err(error) => {
                warn!(
                    caller_launch_id = %caller_launch_id,
                    err = %error,
                    "mcp::launch: failed to look up caller launch record"
                );
                None
            }
        }
    }

    /// 记录 `launching` 任务状态（get_task_status(taskId) 的数据源）并清理旧任务。
    pub(super) fn record_launching_task(&self, task_id: &str, session_id: &str) {
        let mut tasks = self.state.tasks.lock().unwrap_or_else(|e| e.into_inner());
        cleanup_stale_tasks(&mut tasks);
        tasks.insert(
            task_id.to_string(),
            TaskStatus {
                task_id: task_id.to_string(),
                session_id: session_id.to_string(),
                status: "launching".to_string(),
                error: None,
                created_at: std::time::Instant::now(),
            },
        );
    }
}

#[tool_router(router = launch_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 启动 CLI 会话（prompt）或恢复（resumeId），不建 TaskBinding；带父字段时等同 dispatch_task。
    /// 会话内请用 dispatch_task；本工具留给 ctl / UI。
    #[tool]
    pub(super) async fn launch_task(
        &self,
        Parameters(mut params): Parameters<McpLaunchTaskParams>,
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

        // 参数校验：prompt 和 resumeId 互斥，必须且只能提供其一
        if params.prompt.is_some() && params.resume_id.is_some() && !params.allow_resume_with_prompt
        {
            return "错误: prompt 和 resumeId 互斥，不能同时提供".to_string();
        }
        if params.resume_id.is_some() && params.fork_session_id.is_some() {
            return "错误: resumeId 和 forkSessionId 互斥，不能同时提供".to_string();
        }
        if params.prompt.is_none() && params.resume_id.is_none() && params.fork_session_id.is_none()
        {
            return "错误: 必须提供 prompt、resumeId 或 forkSessionId 其中之一".to_string();
        }
        if let Some(fork_session_id) = params.fork_session_id.as_mut() {
            *fork_session_id = fork_session_id.trim().to_string();
            if !cc_cli_adapters::is_valid_fork_session_id(fork_session_id) {
                return "错误: forkSessionId 不是合法的会话 ID".to_string();
            }
        }
        if params
            .prompt
            .as_deref()
            .is_some_and(|prompt| prompt.trim().is_empty())
        {
            return "错误: prompt 不能为空".to_string();
        }
        if params
            .resume_id
            .as_deref()
            .is_some_and(|resume_id| resume_id.trim().is_empty())
        {
            return "错误: resumeId 不能为空".to_string();
        }
        if let Some(resume_id) = params.resume_id.as_mut() {
            *resume_id = resume_id.trim().to_string();
        }

        // 白名单校验（DB 项目 + 工作空间项目）
        if !is_project_registered(&self.state, &params.project_path) {
            return format!("错误: 项目路径 '{}' 未注册", params.project_path);
        }

        let project_context = resolve_project_launch_context(
            &params.project_path,
            params.workspace_name.as_deref(),
            params.profile_id.as_deref(),
            &self.state.workspace_service,
        );
        let yolo_mode = match dispatch_permission_yolo_mode(params.permission_mode.as_deref()) {
            Ok(mode) => mode,
            Err(error) => return format!("错误: {}", error),
        };

        let provider_selection =
            match parse_provider_selection(params.provider_selection.as_deref()) {
                Ok(selection) => selection,
                Err(error) => return format!("错误: {}", error),
            };

        // resume / fork 回到源会话当时的账号（调用方没点名时）。账号已删除不在这里兜底：
        // 解析层会报 PROVIDER_ACCOUNT_NOT_FOUND，下面原样返回。
        replay_account::replay_recorded_account(
            &self.state.launch_history_service,
            params
                .resume_id
                .as_deref()
                .or(params.fork_session_id.as_deref()),
            provider_selection,
            &mut params.provider_id,
            &mut params.provider_account_id,
        );

        // 工作空间和项目绑定由共享解析器决定；Provider、模型和推理强度仍由 TerminalService 解析。
        let ws_name = project_context.workspace_name.clone();
        let ws_path = project_context.workspace_path.clone();
        debug!(workspace = ?ws_name, path = ?ws_path, profile = ?project_context.launch_profile_id, "mcp::launch_task resolved launch context");

        let task_id = uuid::Uuid::new_v4().to_string();
        // launch_id 同时用作 history.project_id（`find_by_launch_id` 的查询键）。
        // 必须在 create_session 之前生成，作为 `?launchId=` 注入子 Claude 的 MCP URL；
        // 这样子 Claude 后续调 launch_task 时我们才能反查到它，串成 #N.M.K 的级联。
        let child_launch_id = format!("orch-{}", uuid::Uuid::new_v4());
        let project_id = child_launch_id.clone();
        let project_name = std::path::Path::new(&params.project_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(params.project_path.as_str())
            .to_string();

        // 解析 CLI 工具类型
        let cli_tool = match parse_launch_cli_tool(
            self.state.local_terminal_service.cli_registry(),
            params.cli_tool.as_deref(),
        ) {
            Ok(tool) => tool,
            Err(error) => return format!("错误: {}", error),
        };
        let requested_cli_tool = params
            .cli_tool
            .as_ref()
            .map(|_| cli_tool.as_id().to_string());

        let runtime = match resolve_launch_runtime(
            &params.project_path,
            ws_name.as_deref(),
            Some(cli_tool.as_id()),
            params.runtime_kind.as_deref(),
            params
                .resume_id
                .as_deref()
                .or(params.fork_session_id.as_deref()),
            &self.state,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return format!("错误: {}", error),
        };

        let launch_cwd =
            match resolve_runtime_launch_cwd(&params.project_path, params.cwd.as_deref(), &runtime)
            {
                Ok(cwd) => cwd,
                Err(error) => return format!("错误: {}", error),
            };

        // 分叉：适配器按 forkSessionId 生成原生分叉启动（claude `--resume <id> --fork-session`、
        // codex `fork <id>`）。不设 resume_id——子会话有自己的 ID，重启时恢复的是子会话。
        if let Some(fork_session_id) = params.fork_session_id.clone() {
            if !cc_cli_adapters::supports_session_fork(cli_tool.as_id()) {
                return format!(
                    "错误: CLI '{}' 不支持分叉（目前支持 claude、codex）",
                    cli_tool.as_id()
                );
            }
            if let Err(error) = validate_fork_runtime(&self.state, &fork_session_id, &runtime) {
                return format!("错误: {}", error);
            }
            let options = params.adapter_options.get_or_insert_with(HashMap::new);
            options.insert(
                "forkSessionId".to_string(),
                serde_json::Value::String(fork_session_id),
            );
            options.insert(
                "forkCwd".to_string(),
                serde_json::Value::String(launch_cwd.clone()),
            );
        }

        // 放在分叉校验之后：超长 prompt 会落盘，校验不过就不该留下没人清理的文件。
        let prompt_delivery = prepare_launch_prompt(
            &params.project_path,
            &task_id,
            if is_resume && !params.allow_resume_with_prompt {
                None
            } else {
                params.prompt
            },
            self.state.terminal_backend.kind(),
        );

        let launch_profile_id = match resolve_orchestrator_launch_profile(
            &self.state.launch_profile_service,
            project_context.launch_profile_id.as_deref(),
            cli_tool.as_id(),
            runtime.kind.as_str(),
            yolo_mode,
            self.state
                .settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
        ) {
            Ok(profile) => profile,
            Err(error) => return format!("错误: {}", error),
        };

        // backfill 起始时刻在 create_launch_session_with_backfill_start 里、创建 PTY 之前捕获：
        // 本地 Windows / WSL Codex 不装 hook，靠 run_launch_history_backfill 启动后扫
        // ~/.codex/sessions 反查 rollout id 回填。

        // 创建 PTY 会话（resume 时传 resume_id）
        // 把 child_launch_id 传进去，TerminalService 会写入 CC_PANES_LAUNCH_ID
        // 环境变量并把它附在 ccpanes MCP URL 的 `?launchId=` 上，让子 Claude
        // 之后再调 launch_task 时能被识别为本会话的 caller。
        //
        // 出生锚点同理必须在此预分配：PTY 建在前端决定落点之前，缺锚点的会话
        // 重启后无法被自动接管，且凭证不可改写、永远补不回来。
        let birth_anchors = mint_birth_anchors();
        let mut create_request = CoreCreateSessionRequest {
            launch_id: Some(child_launch_id.clone()),
            project_path: params.project_path.clone(),
            launch_cwd: Some(launch_cwd.clone()),
            cols: 120,
            rows: 30,
            workspace_name: None,
            provider_id: params.provider_id.clone(),
            provider_account_id: params.provider_account_id.clone(),
            model_id: params.model_id.clone(),
            provider_selection,
            launch_profile_id: None,
            workspace_path: None,
            workspace_snapshot_id: None,
            // layout 由前端解析，后端此刻不可知；见 handle_launch_task 同处注释。
            origin_layout_id: None,
            origin_tab_id: Some(birth_anchors.tab_id.clone()),
            origin_terminal_pane_id: Some(birth_anchors.terminal_pane_id.clone()),
            expected_saved_session_id: None,
            launch_claude: cli_tool != CliTool::None,
            cli_tool,
            resume_id: params.resume_id.clone(),
            skip_mcp: false,
            append_system_prompt: None,
            initial_prompt: prompt_delivery.initial_prompt,
            yolo_mode,
            adapter_options: params.adapter_options.clone(),
            extra_env: dispatch_task_environment(
                params.dispatch_binding_id.as_deref(),
                params.dispatch_task_id.as_deref(),
            ),
            ssh: runtime.ssh.clone(),
            wsl: runtime.wsl.clone(),
        };
        apply_project_launch_context_to_request(&mut create_request, &project_context);
        create_request.launch_profile_id = launch_profile_id.clone();
        let ((session_id, resolved_model_id, resolved_provider), backfill_after_ts) =
            match create_launch_session_with_backfill_start(
                self.state.terminal_backend.clone(),
                Some(self.state.session_restore_service.clone()),
                self.state.session_creator.clone(),
                create_request,
                prompt_delivery.deferred_prompt,
                PASTE_READY_WAIT_TIMEOUT,
            )
            .await
            {
                Ok(created) => created,
                Err(e) => {
                    error!(err = %e, "mcp::launch_task failed to create session");
                    let runtime_notice = runtime
                        .notice
                        .as_deref()
                        .map(|notice| format!("{} ", notice))
                        .unwrap_or_default();
                    return format!("错误: 创建会话失败: {}{}", runtime_notice, e);
                }
            };

        // Persist the session association before the remaining launch-history
        // and frontend work. The final dispatch_task update below still writes
        // the complete envelope and is intentionally retained as a retry path.
        if let Some(binding_id) = params.dispatch_binding_id.as_deref() {
            if let Err(error) = self.mark_dispatch_binding_started(binding_id, &session_id) {
                warn!(
                    binding_id,
                    session_id,
                    err = %error,
                    "mcp::launch_task could not persist early dispatch binding"
                );
            }
        }

        if let Err(error) = self
            .state
            .history_watch_manager
            .on_session_created(&session_id, &params.project_path)
        {
            warn!(session_id = %session_id, err = %error, "mcp::launch_task failed to start local history watcher");
        }

        // 记录任务状态 + 清理旧任务
        self.record_launching_task(&task_id, &session_id);

        // 同步落 launch_history 行：project_id 就是 child_launch_id，pty_session_id
        // 一并写入。这样如果子 Claude 启动后立即再调 launch_task，
        // `find_by_launch_id(child_launch_id)` 能直接命中并拿到 pty_session_id，
        // 从而把孙标签认成 #N.M.K。
        // 这是后端 in-process 路径，不走 GUI 的 `historyService.add` 异步流。
        //
        // 极窄竞态（已知，不阻塞合并）：`create_session` 已经把 PTY spawn 起来；
        // 子 Claude 进程理论上可以在我们 INSERT 之前就发出第一次 launch_task。
        // 实测窗口 = "SQLite 同步 insert（亚毫秒）" vs "子进程冷启动到能发 MCP
        // 请求（秒级）"，相差两个数量级。如果未来出现"孙标签偶发降级到顶层"
        // 的现场，再考虑把 history 写入提前到 spawn 之前（需要 launch_id ↔
        // pty_session_id 的内存映射，或把 insert 移进 TerminalService 内部）。
        let provider_selection_str = params.provider_selection.as_deref();
        let wsl_distro = runtime.wsl.as_ref().and_then(|wsl| wsl.distro.as_deref());
        if let Err(error) = self.state.launch_history_service.add_with_pty_session(
            &child_launch_id,
            &project_name,
            &params.project_path,
            &session_id,
            cli_tool.as_id(),
            runtime.kind.as_str(),
            wsl_distro,
            ws_name.as_deref(),
            ws_path.as_deref(),
            Some(&launch_cwd),
            resolved_provider.provider_id.as_deref(),
            resolved_provider.account_id.as_deref(),
            resolved_model_id.as_deref(),
            provider_selection_str,
            launch_profile_id.as_deref(),
            None,
        ) {
            warn!(
                child_launch_id = %child_launch_id,
                err = %error,
                "mcp::launch_task: failed to insert launch_history; grandchild numbering may degrade"
            );
        }

        // 本地 / WSL Codex 经 orchestrator 启动时不装 hook、不会自报 resume_session_id，
        // 也不走 GUI 的 startLaunchHistoryBackfill。这里补一个后端兜底回填：扫
        // ~/.codex/sessions 反查刚生成的 rollout id 回填 + emit history-updated，让 reload
        // 能自动恢复。仅新会话（无 resume_id）需要；resume 启动本就带 id。
        spawn_codex_launch_history_backfill_if_needed(
            self.state.session_creator.as_ref(),
            self.state.launch_history_service.clone(),
            cli_tool,
            params.resume_id.as_deref(),
            runtime.kind.as_str(),
            wsl_distro,
            &child_launch_id,
            &session_id,
            &params.project_path,
            &launch_cwd,
            &backfill_after_ts,
        );

        // 通知前端
        // 推导 parent_session_id：当前 MCP 调用是否来自某个已知 Claude 实例。
        // caller_launch_id 由 URL query 注入；外部 Claude Code 或 REST 直连时为
        // None，结果落到顶层。
        let parent_session_id = self.resolve_parent_session_from_caller(caller_launch_id);

        let event = OrchestratorLaunchEvent {
            task_id: task_id.clone(),
            session_id: session_id.clone(),
            project_path: params.project_path.clone(),
            launch_cwd: Some(launch_cwd),
            project_id,
            workspace_name: ws_name,
            provider_id: resolved_provider.provider_id.clone(),
            provider_account_id: resolved_provider.account_id.clone(),
            model_id: resolved_model_id.clone(),
            provider_selection: params.provider_selection.clone(),
            launch_profile_id: launch_profile_id.clone(),
            workspace_path: ws_path,
            title: params.title.clone(),
            resume_id: params.resume_id.clone(),
            pane_id: params.pane_id.clone(),
            layout_id: params.layout_id.clone(),
            layout_name: params.layout_name.clone(),
            tab_id: Some(birth_anchors.tab_id),
            terminal_pane_id: Some(birth_anchors.terminal_pane_id),
            cli_tool: requested_cli_tool,
            runtime_kind: runtime.kind.as_str().to_string(),
            runtime_source: runtime.source.to_string(),
            notice: runtime.notice.clone(),
            wsl: runtime.wsl.clone(),
            ssh: runtime.ssh.clone(),
            placement: params.placement.clone(),
            parent_session_id,
        };
        let _ = self.state.ui.announce_launch(&event);

        serde_json::json!({
            "taskId": task_id,
            "sessionId": session_id,
            "launchId": child_launch_id,
            "status": "launching",
            "runtimeKind": runtime.kind.as_str(),
            "runtimeSource": runtime.source,
            "profileId": launch_profile_id,
            "notice": runtime.notice,
            // 实际用的供应商和账号（成对）；dispatch_task 把它们写进派发信封，重派时回到同一对。
            "providerId": resolved_provider.provider_id,
            "providerAccountId": resolved_provider.account_id
        })
        .to_string()
    }
}

pub(super) async fn create_launch_session(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    mut request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<(String, Option<String>, ResolvedLaunchProvider), String> {
    let (session_id, _, _, resolved_model_id, resolved_provider) =
        create_backend_session_with_deadline(
            terminal_backend.clone(),
            session_restore_service.clone(),
            session_creator.clone(),
            request.clone(),
        )
        .await?;

    let Some(prompt) = deferred_prompt else {
        return Ok((session_id, resolved_model_id, resolved_provider));
    };

    if wait_for_paste_ready(terminal_backend.clone(), &session_id, ready_timeout).await? {
        submit_text_to_session(terminal_backend.backend(), &session_id, &prompt)
            .await
            .map_err(|error| error.to_string())?;
        return Ok((session_id, resolved_model_id, resolved_provider));
    }

    warn!(
        session_id = %session_id,
        timeout_ms = ready_timeout.as_millis() as u64,
        "paste readiness timed out; restarting launch with positional prompt"
    );
    let stale_session_id = session_id.clone();
    backend_call_for_state(terminal_backend.clone(), move |backend| {
        backend.kill(&stale_session_id)
    })
    .await?;

    request.initial_prompt = Some(prompt);
    let (session_id, _, _, resolved_model_id, resolved_provider) =
        create_backend_session_with_deadline(
            terminal_backend,
            session_restore_service,
            session_creator,
            request,
        )
        .await?;
    Ok((session_id, resolved_model_id, resolved_provider))
}

/// 一次启动实际用的供应商和账号。两者是一对：账号 id 只在它所属的供应商里有意义
/// （各家都有个叫 `default` 的密钥账号），落库 / 恢复 / 重派都必须成对带着。
/// 后端没报（旧 daemon、原生启动）时各自退回请求里点名的值。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ResolvedLaunchProvider {
    pub(super) provider_id: Option<String>,
    pub(super) account_id: Option<String>,
}

/// 所有 orchestrator 侧的会话创建都汇到这里（launch_task 两次创建路径 + runner），
/// 因此出生凭证落库也放在这一层的成功出口——上层任何新增调用点自动获得凭证。
pub(super) async fn create_backend_session_with_deadline(
    terminal_backend: Arc<TerminalBackendState>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    session_creator: Arc<dyn SessionCreator>,
    request: CoreCreateSessionRequest,
) -> std::result::Result<
    (
        String,
        Arc<dyn TerminalBackend>,
        bool,
        Option<String>,
        ResolvedLaunchProvider,
    ),
    String,
> {
    let launch_id = request.launch_id.clone();
    let mut observation_request = request.clone();
    let recover_state = terminal_backend.clone();
    let mut create_task = tokio::task::spawn_blocking(move || {
        session_creator
            .create_session(&recover_state, request)
            .map(|created| {
                (
                    created.session_id,
                    created.backend,
                    created.reused_existing,
                    created.resolved_model_id,
                    ResolvedLaunchProvider {
                        provider_id: created.resolved_provider_id,
                        account_id: created.resolved_account_id,
                    },
                )
            })
            .map_err(|error| error.to_string())
    });

    match tokio::time::timeout(CREATE_LAUNCH_DEADLINE, &mut create_task).await {
        Ok(result) => {
            let (session_id, backend, reused_existing, resolved_model_id, resolved) =
                result.map_err(|error| error.to_string())??;
            // 会话恢复记「实际用的供应商和账号」这一对；后端没报（旧 daemon、原生启动）
            // 才退回请求里点名的。供应商可能是继承来的（运行配置 / 工作空间 / 默认值），
            // 之后换掉了也要回到原来那家。
            let resolved_provider = ResolvedLaunchProvider {
                provider_id: resolved
                    .provider_id
                    .or_else(|| observation_request.provider_id.clone()),
                account_id: resolved
                    .account_id
                    .or_else(|| observation_request.provider_account_id.clone()),
            };
            observation_request.provider_id = resolved_provider.provider_id.clone();
            observation_request.provider_account_id = resolved_provider.account_id.clone();
            // 出生凭证必须在 session id 返回给调用方之前落进 SQLite（与 Tauri 命令 /
            // REST 两条路径同款 fail-closed 语义）。缺凭证的会话在 app 重启后被
            // identity-mismatch 永久拦下，无法自动接管。
            if let Some(restore_service) = session_restore_service {
                let persist_backend = backend.clone();
                let persist_session_id = session_id.clone();
                tokio::task::spawn_blocking(move || {
                    cc_panes_core::services::persist_created_session_or_cleanup(
                        persist_backend.as_ref(),
                        restore_service.as_ref(),
                        &observation_request,
                        &persist_session_id,
                        reused_existing,
                    )
                })
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            }
            Ok((
                session_id,
                backend,
                reused_existing,
                resolved_model_id,
                resolved_provider,
            ))
        }
        Err(_) => {
            if let Some(launch_id) = launch_id {
                let cancel_backend = terminal_backend.backend();
                tokio::spawn(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        cancel_backend.cancel_launch(&launch_id)
                    })
                    .await;
                });
            }
            tokio::spawn(async move {
                if let Ok(Ok((session_id, backend, reused_existing, ..))) = create_task.await {
                    let _ = tokio::task::spawn_blocking(move || {
                        if reused_existing {
                            backend.release_session(&session_id)
                        } else {
                            backend.kill_with_reason(&session_id, KillReason::LaunchTimeout)
                        }
                    })
                    .await;
                }
            });
            Err(format!(
                "[LAUNCH_TIMEOUT] Terminal launch exceeded {}ms",
                CREATE_LAUNCH_DEADLINE.as_millis()
            ))
        }
    }
}

/// 智能提交：写入文本 → 延迟 → 发 Enter，确保 ink-text-input 正确识别提交
/// 参考: https://github.com/anthropics/claude-code/issues/15553
///
/// 直接复用 TerminalService::submit_text_to_session——它持有 per-session 输入锁
/// 覆盖 "写文本 + sleep + 写 Enter" 的完整序列（fix C2）。此前 orchestrator 自己
/// 拆成两次独立 write，未持锁，多个 worker 同时向同一 leader 报告时文本会交错，
/// 提交给 leader PTY 的是拼接乱码。整段放进 spawn_blocking（含内部 sleep）避免
/// 阻塞 tokio worker。
pub(super) async fn submit_text_to_session(
    backend: Arc<dyn TerminalBackend>,
    session_id: &str,
    text: &str,
) -> std::result::Result<(), anyhow::Error> {
    let sid = session_id.to_string();
    let txt = text.to_string();
    tokio::task::spawn_blocking(move || backend.submit_text_to_session(&sid, &txt))
        .await?
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}
