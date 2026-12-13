//! 启动 CLI 会话（docs/121 1.14）：launch_task 工具（管线在 `launch_service.rs`，2.8）、
//! 父会话推导与 tasks 表登记、建会话（带截止时间与晚到回收）和智能提交。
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

/// 推导 parent_session_id：当前调用是否来自某个已知 CLI 实例。
/// caller_launch_id 由 MCP URL query 注入；外部 Claude Code 或 REST 直连时为
/// None，结果落到顶层。launch_task、open_terminal_tab 与派发归属共用。
pub(super) fn resolve_parent_session(
    state: &AppState,
    caller_launch_id: Option<String>,
) -> Option<String> {
    let caller_launch_id = caller_launch_id?;
    // daemon 模式下会话建在 daemon 进程，必须走 backend 反查；失败再退回
    // launch_history DB（跨进程持久，但异步 backfill 可能尚未落库）。
    if let Some(session_id) = state
        .terminal_backend
        .backend()
        .find_session_id_by_launch_id(&caller_launch_id)
        .ok()
        .flatten()
    {
        return Some(session_id);
    }

    match state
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

/// 记录 `launching` 任务状态（`get_task_status(taskId)` / `/api/task-status` 的数据源）并清理旧任务。
pub(super) fn record_launching_task(state: &AppState, task_id: &str, session_id: &str) {
    let mut tasks = state.tasks.lock().unwrap_or_else(|e| e.into_inner());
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

impl McpToolHandler {
    /// 见 [`resolve_parent_session`]。
    pub(super) fn resolve_parent_session_from_caller(
        &self,
        caller_launch_id: Option<String>,
    ) -> Option<String> {
        resolve_parent_session(&self.state, caller_launch_id)
    }

    /// 见 [`record_launching_task`]。
    pub(super) fn record_launching_task(&self, task_id: &str, session_id: &str) {
        record_launching_task(&self.state, task_id, session_id);
    }
}

#[tool_router(router = launch_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 启动 CLI 会话（prompt）或恢复（resumeId），不建 TaskBinding；带父字段时等同 dispatch_task。
    /// 会话内请用 dispatch_task；本工具留给 ctl / UI。
    #[tool]
    pub(super) async fn launch_task(
        &self,
        Parameters(params): Parameters<McpLaunchTaskParams>,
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
        match LaunchService::new(&self.state)
            .launch(LaunchSpec::from_mcp(params, caller_launch_id))
            .await
        {
            Ok(outcome) => outcome.mcp_json(),
            Err(error) => error.mcp_message(),
        }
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
