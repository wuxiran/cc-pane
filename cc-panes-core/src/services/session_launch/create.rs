//! 建会话：截止时间、取消、晚到成功回收、出生凭证落库、多行 prompt 等就绪后粘贴，
//! 以及 Codex launch-history 回填的判定。创建边界本身是 [`LaunchSessionBackend`] 端口。
use super::*;

pub async fn launch_session(
    sessions: Arc<dyn LaunchSessionBackend>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<(String, Option<String>, ResolvedLaunchProvider), String> {
    launch_session_fenced(
        sessions,
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
        None,
    )
    .await
    .map_err(LaunchSessionError::into_message)
}

/// A created session: id, resolved model id, resolved provider.
pub type LaunchedSession = (String, Option<String>, ResolvedLaunchProvider);

/// Why [`launch_session_fenced`] stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchSessionError {
    /// Nothing of this launch is alive (as before S4).
    Failed(String),
    /// A session exists and then a later step (paste readiness, submit, killing
    /// the stale session before the retry) failed. A fenced launch must still run
    /// its post-check on `session_id`.
    FailedWithSession { session_id: String, error: String },
    /// An enforced fence was lost at a checkpoint inside the create step (before
    /// pasting the deferred prompt, or before the retry create). `live` is the
    /// session that exists at that point and must be compensated.
    Fenced {
        stage: FenceStage,
        reason: String,
        live: Option<String>,
    },
}

impl LaunchSessionError {
    /// The pre-S4 error text (fenced errors only occur with a fence).
    pub fn into_message(self) -> String {
        match self {
            LaunchSessionError::Failed(error)
            | LaunchSessionError::FailedWithSession { error, .. } => error,
            LaunchSessionError::Fenced { reason, .. } => reason,
        }
    }
}

/// [`launch_session`] with the S4 checkpoints of an *enforced* launch fence
/// (docs/123 §5.6): before the deferred prompt is pasted into the new session,
/// and before the paste-timeout retry creates a second one. `None` is exactly
/// [`launch_session`]. The pre-create and post-create checks are the pipeline's.
pub async fn launch_session_fenced(
    sessions: Arc<dyn LaunchSessionBackend>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    mut request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
    fence: Option<&LaunchFence>,
) -> std::result::Result<LaunchedSession, LaunchSessionError> {
    let (session_id, _, _, resolved_model_id, resolved_provider) = create_session_with_deadline(
        sessions.clone(),
        session_restore_service.clone(),
        request.clone(),
    )
    .await
    .map_err(|error| match fence {
        // The host refused before creating anything (its term is draining or
        // over): an enforced launch is cleanly fenced, so recovery re-dispatches.
        Some(fence) if fence.enforce() && error.starts_with(HANDOVER_REFUSED_BEFORE_CREATE) => {
            LaunchSessionError::Fenced {
                stage: FenceStage::BeforeCreate,
                reason: error,
                live: None,
            }
        }
        _ => LaunchSessionError::Failed(error),
    })?;

    let Some(prompt) = deferred_prompt else {
        return Ok((session_id, resolved_model_id, resolved_provider));
    };
    let after_session = |error: String| LaunchSessionError::FailedWithSession {
        session_id: session_id.clone(),
        error,
    };
    let checkpoint = |stage: FenceStage, live: String| async move {
        match fence {
            Some(fence) => fence
                .admit(stage)
                .await
                .map_err(|reason| LaunchSessionError::Fenced {
                    stage,
                    reason,
                    live: Some(live),
                }),
            None => Ok(()),
        }
    };

    let ready = wait_for_paste_ready(sessions.as_ref(), &session_id, ready_timeout)
        .await
        .map_err(after_session)?;
    if ready {
        checkpoint(FenceStage::BeforePaste, session_id.clone()).await?;
        submit_text_to_session(sessions.backend(), &session_id, &prompt)
            .await
            .map_err(|error| after_session(error.to_string()))?;
        return Ok((session_id, resolved_model_id, resolved_provider));
    }

    warn!(
        session_id = %session_id,
        timeout_ms = ready_timeout.as_millis() as u64,
        "paste readiness timed out; restarting launch with positional prompt"
    );
    // A fenced launch must not start a second session after losing the lease;
    // the stale one is then compensated (with confirmation) by the pipeline.
    checkpoint(FenceStage::BeforeRetry, session_id.clone()).await?;
    let stale_session_id = session_id.clone();
    match fence {
        // Enforced (S4 review round 2): the first session must be *confirmed* dead
        // before a second one may exist, and ownership is re-checked right before
        // the retry create. Unconfirmed teardown is a failure with the first session
        // still accounted for, so the pipeline's post-check can only end unclean.
        Some(fence) => {
            let confirmed = blocking_backend_call(sessions.backend(), move |backend| {
                backend.kill_and_confirm(
                    &stale_session_id,
                    KillReason::LaunchTimeout,
                    FENCED_KILL_CONFIRM_TIMEOUT,
                )
            })
            .await
            .map_err(after_session)?;
            if let KillConfirmation::Unconfirmed(why) = confirmed {
                return Err(after_session(format!(
                    "paste-timeout teardown of {session_id} not confirmed: {why}"
                )));
            }
            fence
                .admit(FenceStage::BeforeRetry)
                .await
                .map_err(|reason| LaunchSessionError::Fenced {
                    stage: FenceStage::BeforeRetry,
                    reason: format!("{reason} (first session {session_id} confirmed dead)"),
                    live: None,
                })?;
        }
        None => {
            blocking_backend_call(sessions.backend(), move |backend| {
                backend.kill(&stale_session_id)
            })
            .await
            .map_err(after_session)?;
        }
    }

    request.initial_prompt = Some(prompt);
    let (session_id, _, _, resolved_model_id, resolved_provider) =
        create_session_with_deadline(sessions, session_restore_service, request)
            .await
            .map_err(|error| match fence {
                // As for the first create: the host refused before creating the
                // retry session, and the first one is confirmed dead above, so
                // nothing of this launch is alive.
                Some(fence)
                    if fence.enforce() && error.starts_with(HANDOVER_REFUSED_BEFORE_CREATE) =>
                {
                    LaunchSessionError::Fenced {
                        stage: FenceStage::BeforeRetry,
                        reason: format!("{error} (first session {session_id} confirmed dead)"),
                        live: None,
                    }
                }
                _ => LaunchSessionError::Failed(error),
            })?;
    Ok((session_id, resolved_model_id, resolved_provider))
}

/// 一次启动实际用的供应商和账号。两者是一对：账号 id 只在它所属的供应商里有意义
/// （各家都有个叫 `default` 的密钥账号），落库 / 恢复 / 重派都必须成对带着。
/// 后端没报（旧 daemon、原生启动）时各自退回请求里点名的值。
///
/// 顺带捎上后端报的非致命启动提示（请求的模型 / 推理强度没有原样生效等），启动管线把它们
/// 交回启动方（`launchWarnings`）；不参与落库 / 恢复。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedLaunchProvider {
    pub provider_id: Option<String>,
    pub account_id: Option<String>,
    pub launch_warnings: Vec<String>,
}

/// 所有 orchestrator 侧的会话创建都汇到这里（launch_task 两次创建路径 + runner），
/// 因此出生凭证落库也放在这一层的成功出口——上层任何新增调用点自动获得凭证。
pub async fn create_session_with_deadline(
    sessions: Arc<dyn LaunchSessionBackend>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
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
    let creator = sessions.clone();
    let mut create_task = tokio::task::spawn_blocking(move || {
        creator
            .create_session(request)
            .map(|created| {
                (
                    created.session_id,
                    created.backend,
                    created.reused_existing,
                    created.resolved_model_id,
                    ResolvedLaunchProvider {
                        provider_id: created.resolved_provider_id,
                        account_id: created.resolved_account_id,
                        launch_warnings: created.launch_warnings,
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
                launch_warnings: resolved.launch_warnings,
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
                    crate::services::persist_created_session_or_cleanup(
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
                let cancel_backend = sessions.backend();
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
pub async fn submit_text_to_session(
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

/// 本地 / WSL Codex 经 orchestrator 启动时不装 hook、不会自报 resume_session_id，
/// 需要后端兜底 backfill；resume 启动本就带 id，SSH 扫不到远端 rollout。
pub fn needs_codex_launch_history_backfill(
    cli_tool: CliTool,
    resume_id: Option<&str>,
    runtime_kind: &str,
) -> bool {
    resume_id.is_none()
        && cc_cli_adapters::resume_id_strategy_for(cli_tool.as_id())
            .title_fallback()
            .is_some_and(|scan| scan.runtimes.supports(runtime_kind))
}

/// `launch_task` 的建会话步骤：先取 Codex launch-history backfill 的扫描起点，再建 PTY。
/// 起点必须早于 PTY spawn，否则 rollout 已生成但 mtime 早于扫描起点会被跳过。
/// 只依赖 [`LaunchSessionBackend`] 端口，桌面与 daemon 宿主各自实现。
pub async fn launch_session_with_backfill_start(
    sessions: Arc<dyn LaunchSessionBackend>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
) -> std::result::Result<((String, Option<String>, ResolvedLaunchProvider), String), String> {
    launch_session_with_backfill_start_fenced(
        sessions,
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
        None,
    )
    .await
    .map_err(LaunchSessionError::into_message)
}

/// [`launch_session_with_backfill_start`] with an enforced launch fence (S4).
pub async fn launch_session_with_backfill_start_fenced(
    sessions: Arc<dyn LaunchSessionBackend>,
    session_restore_service: Option<Arc<SessionRestoreService>>,
    request: CoreCreateSessionRequest,
    deferred_prompt: Option<String>,
    ready_timeout: std::time::Duration,
    fence: Option<&LaunchFence>,
) -> std::result::Result<(LaunchedSession, String), LaunchSessionError> {
    let backfill_after_ts = chrono::Utc::now().to_rfc3339();
    let created = launch_session_fenced(
        sessions,
        session_restore_service,
        request,
        deferred_prompt,
        ready_timeout,
        fence,
    )
    .await?;
    Ok((created, backfill_after_ts))
}

/// `launch_task` 建好会话、落 launch_history 行之后的 Codex 兜底回填：需要时按**实际启动目录**
/// 与建会话前取的起点派一次 backfill。返回是否派了。拆出来只为可测，行为不变。
#[allow(clippy::too_many_arguments)]
pub fn spawn_codex_backfill_if_needed(
    backfill: &dyn LaunchHistoryBackfill,
    launch_history_service: Arc<LaunchHistoryService>,
    cli_tool: CliTool,
    resume_id: Option<&str>,
    runtime_kind: &str,
    wsl_distro: Option<&str>,
    launch_id: &str,
    pty_session_id: &str,
    project_path: &str,
    launch_cwd: &str,
    after_ts: &str,
) -> bool {
    if !needs_codex_launch_history_backfill(cli_tool, resume_id, runtime_kind) {
        return false;
    }
    // Match the actual launch directory; detection normalizes Windows/UNC/POSIX
    // representations without replacing workspace configuration metadata.
    backfill.spawn_launch_history_backfill(
        launch_history_service,
        LaunchHistoryBackfillRequest {
            launch_id: launch_id.to_string(),
            pty_session_id: pty_session_id.to_string(),
            cli_tool: cli_tool.as_id().to_string(),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: wsl_distro.map(str::to_string),
            project_path: project_path.to_string(),
            workspace_path: Some(launch_cwd.to_string()),
            after_ts: after_ts.to_string(),
        },
    );
    true
}
