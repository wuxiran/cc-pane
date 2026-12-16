use std::collections::HashMap;

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    Extension, Json,
};
use cc_panes_core::{
    models::{
        CliTool, CreateSessionRequest as CoreCreateSessionRequest, LaunchProviderSelection,
        RecoverySnapshotDto, SshConnectionInfo, TerminalGeometry, TerminalRecoverySnapshot,
        TerminalReplaySnapshot,
    },
    services::{
        live_resume_session::{
            find_live_session_for_resume, resume_dedupe_key, resume_launch_lock,
        },
        resolve_terminal_path_link as resolve_core_terminal_path_link,
        session_provenance_persist::persist_created_session_or_cleanup,
        terminal_service::{KillReason, SessionOutput},
        CreateSessionOutcome, CreatedLaunchHistory, ResolvedTerminalPathLink, SessionStatusInfo,
        TerminalAdoptionSnapshot, TerminalBackend, FORCE_CLAIM_UNSUPPORTED,
    },
    utils::{error::AppError, normalize_session_request_for_current_host, AppResult},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::state::AppState;
use crate::web_auth::{DeviceTokenAuth, RequestOrigin};

/// 远程来源请求强制抢占被拒（设置「允许远程强制抢占」未开启）。前端据此给出可读提示。
pub const FORCE_ADOPT_REMOTE_DENIED: &str = "FORCE_ADOPT_REMOTE_DENIED";

const WEB_CREATE_DEADLINE: Duration = Duration::from_secs(45);

fn cleanup_late_session(
    backend: &dyn TerminalBackend,
    outcome: CreateSessionOutcome,
) -> AppResult<()> {
    if outcome.reused_existing {
        backend.release_session(&outcome.session_id)
    } else {
        backend.kill_with_reason(&outcome.session_id, KillReason::LaunchTimeout)
    }
}

fn terminal_operation_error(error: impl ToString) -> (StatusCode, String) {
    let message = error.to_string();
    let status = if message.contains("SESSION_CLAIMED") {
        StatusCode::CONFLICT
    } else if message.contains(FORCE_CLAIM_UNSUPPORTED) {
        // 运行中的 daemon 过旧、不认识强制抢占：能力缺失而非服务端故障。
        StatusCode::NOT_IMPLEMENTED
    } else if message.contains("not found") || message.contains("Not found") {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    (status, message)
}

fn launch_project_name(project_path: &str) -> String {
    let trimmed = project_path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

type TerminalPathLinkHttpError = (StatusCode, Json<AppError>);

fn terminal_path_link_error(error: AppError) -> TerminalPathLinkHttpError {
    let status = match error.code() {
        Some("TERMINAL_PATH_INVALID" | "TERMINAL_PATH_OUTSIDE_ROOT") => StatusCode::BAD_REQUEST,
        Some("TERMINAL_PATH_CONTEXT_UNAVAILABLE" | "TERMINAL_PATH_UNAVAILABLE") => {
            StatusCode::NOT_FOUND
        }
        Some("TERMINAL_PATH_REMOTE_UNSUPPORTED" | "TERMINAL_PATH_TYPE_UNSUPPORTED") => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(error))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveTerminalPathLinkRequest {
    pub session_id: String,
    pub raw_path: String,
}

pub async fn resolve_terminal_path_link(
    State(state): State<AppState>,
    Json(request): Json<ResolveTerminalPathLinkRequest>,
) -> Result<Json<ResolvedTerminalPathLink>, TerminalPathLinkHttpError> {
    let backend = state.terminal_backend.clone();
    tokio::task::spawn_blocking(move || {
        let context = backend.terminal_link_context(&request.session_id)?;
        resolve_terminal_path_link_for_context(context, &request.raw_path)
    })
    .await
    .map_err(|error| terminal_path_link_error(AppError::from(error.to_string())))?
    .map(Json)
    .map_err(terminal_path_link_error)
}

fn resolve_terminal_path_link_for_context(
    context: Option<cc_panes_core::services::TerminalLinkContext>,
    raw_path: &str,
) -> AppResult<ResolvedTerminalPathLink> {
    let context = context.ok_or_else(|| {
        AppError::coded(
            "TERMINAL_PATH_CONTEXT_UNAVAILABLE",
            "The terminal path context is unavailable",
        )
    })?;
    resolve_core_terminal_path_link(&context, raw_path)
}

#[cfg(test)]
mod terminal_path_link_tests {
    use super::*;

    #[test]
    fn terminal_path_link_route_maps_typed_errors_without_paths() {
        let (status, body) = terminal_path_link_error(AppError::coded(
            "TERMINAL_PATH_OUTSIDE_ROOT",
            "The terminal path is outside the session project",
        ));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body.0.code(), Some("TERMINAL_PATH_OUTSIDE_ROOT"));
        assert!(!body.0.message().contains("C:\\"));
    }

    #[test]
    fn terminal_path_link_route_fails_closed_without_context() {
        let error = resolve_terminal_path_link_for_context(None, "src/main.rs")
            .expect_err("missing context");
        assert_eq!(error.code(), Some("TERMINAL_PATH_CONTEXT_UNAVAILABLE"));
    }
}

fn summarize_terminal_input(data: &str) -> serde_json::Value {
    let chars: Vec<String> = data
        .chars()
        .take(24)
        .map(|ch| ch.escape_default().to_string())
        .collect();
    let code_points: Vec<String> = data
        .chars()
        .take(24)
        .map(|ch| format!("{:x}", ch as u32))
        .collect();
    let bytes: Vec<String> = data
        .as_bytes()
        .iter()
        .take(32)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    serde_json::json!({
        "chars": chars,
        "charCount": data.chars().count(),
        "utf8Bytes": data.len(),
        "codePoints": code_points,
        "bytes": bytes,
        "truncated": data.chars().count() > 24 || data.len() > 32,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    /// Full core launch request fields. `project_path` is kept implicit for
    /// compatibility with the original web terminal endpoint via `cwd`.
    #[serde(flatten)]
    pub core: PartialCreateSessionRequest,
    /// Working directory (optional, falls back to server default)
    pub cwd: Option<String>,
    /// 续接时即使这个对话已有 PTY 在跑也新开一份（默认 false = 复用在跑的那个）。
    /// 只给确实需要第二份的调用方留的口子；手机 / 网页正常续接不要带。
    #[serde(default)]
    pub force_new: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialCreateSessionRequest {
    pub launch_id: Option<String>,
    pub project_path: Option<String>,
    #[serde(default)]
    pub launch_cwd: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub workspace_name: Option<String>,
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_account_id: Option<String>,
    pub model_id: Option<String>,
    #[serde(default)]
    pub provider_selection: LaunchProviderSelection,
    pub launch_profile_id: Option<String>,
    pub workspace_path: Option<String>,
    pub workspace_snapshot_id: Option<String>,
    pub origin_layout_id: Option<String>,
    pub origin_tab_id: Option<String>,
    pub origin_terminal_pane_id: Option<String>,
    pub expected_saved_session_id: Option<String>,
    #[serde(default)]
    pub launch_claude: bool,
    /// 严格解析：未知 id 报错，不回落到 Claude（见 core `deserialize_live_cli_tool`）。
    #[serde(
        default,
        deserialize_with = "cc_panes_core::models::deserialize_live_cli_tool"
    )]
    pub cli_tool: CliTool,
    pub resume_id: Option<String>,
    #[serde(default)]
    pub skip_mcp: bool,
    pub append_system_prompt: Option<String>,
    #[serde(default, alias = "prompt")]
    pub initial_prompt: Option<String>,
    #[serde(default)]
    pub yolo_mode: Option<bool>,
    #[serde(default)]
    pub adapter_options: Option<HashMap<String, serde_json::Value>>,
    #[serde(default)]
    pub extra_env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub ssh: Option<SshConnectionInfo>,
    #[serde(default)]
    pub wsl: Option<cc_panes_core::models::WslLaunchInfo>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionResponse {
    pub session_id: String,
    pub resolved_model_id: Option<String>,
    /// 实际用的供应商账号；前端把它写回 tab，之后恢复 / 续接才会回到同一个账号。
    pub resolved_account_id: Option<String>,
    /// 实际用的供应商（请求没点名时 = 继承来的那一家），和 `resolved_account_id` 成对。
    pub resolved_provider_id: Option<String>,
    /// true = 这个对话已有 PTY 在跑，没有新建，`session_id` 就是那个在跑的会话（attach 它即可）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reused_existing: bool,
}

#[derive(Deserialize)]
pub struct ResizeRequest {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteRequest {
    pub data: String,
    /// `"system"` = 前端代答的终端查询回复（CPR / DA / OSC 颜色）。缺省视为用户输入。
    /// 两者待遇相反：回显开着时按键**应该**回显，代答回复必须抑制。
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitRequest {
    pub text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputQuery {
    pub lines: Option<usize>,
}

/// POST /api/sessions — create a new terminal session
pub async fn create_session(
    State(state): State<AppState>,
    Json(req): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<CreateSessionResponse>), (StatusCode, String)> {
    if req.core.ssh.is_some() && req.core.wsl.is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            "SSH and WSL launch options cannot be combined".to_string(),
        ));
    }

    let force_new = req.force_new;
    let project_path = req
        .core
        .project_path
        .or(req.cwd)
        .unwrap_or_else(|| state.default_cwd.clone());

    let core_request = normalize_session_request_for_current_host(CoreCreateSessionRequest {
        launch_cwd: req.core.launch_cwd,
        launch_id: req.core.launch_id,
        project_path,
        cols: req.core.cols.unwrap_or(120),
        rows: req.core.rows.unwrap_or(30),
        workspace_name: req.core.workspace_name,
        provider_id: req.core.provider_id,
        provider_account_id: req.core.provider_account_id,
        model_id: req.core.model_id,
        provider_selection: req.core.provider_selection,
        launch_profile_id: req.core.launch_profile_id,
        workspace_path: req.core.workspace_path,
        workspace_snapshot_id: req.core.workspace_snapshot_id,
        origin_layout_id: req.core.origin_layout_id,
        origin_tab_id: req.core.origin_tab_id,
        origin_terminal_pane_id: req.core.origin_terminal_pane_id,
        expected_saved_session_id: req.core.expected_saved_session_id,
        launch_claude: req.core.launch_claude,
        cli_tool: req.core.cli_tool,
        resume_id: req.core.resume_id,
        skip_mcp: req.core.skip_mcp,
        append_system_prompt: req.core.append_system_prompt,
        initial_prompt: req.core.initial_prompt,
        yolo_mode: req.core.yolo_mode,
        adapter_options: req.core.adapter_options,
        extra_env: req.core.extra_env,
        ssh: req.core.ssh,
        wsl: req.core.wsl,
    });

    // 同一个对话只跑一份：检查 → 创建 → 绑定启动记录全程持有该对话的锁，
    // 并发的第二个请求进来时能看到第一个刚建好的 PTY。
    let resume_guard = match resume_dedupe_key(&core_request).filter(|_| !force_new) {
        Some((cli_tool, resume_id)) => {
            let guard = resume_launch_lock(&cli_tool, &resume_id).lock_owned().await;
            if let Some(response) =
                reuse_live_resume_session(&state, &cli_tool, &resume_id, &core_request).await?
            {
                return Ok((StatusCode::OK, Json(response)));
            }
            Some(guard)
        }
        None => None,
    };

    let mut observation_request = core_request.clone();
    // 常驻 daemon 的运行配置可能过期（旧二进制不热重载）：YOLO 未显式指定时，用本进程最新的
    // 运行配置算出实际生效值再下发。只影响这次启动，落库的请求保持「跟随运行配置」。
    let mut core_request = core_request;
    let workspace = core_request
        .workspace_name
        .as_deref()
        .and_then(|name| state.workspace_service.get_workspace(name).ok());
    state
        .launch_profile_service
        .pin_effective_yolo_mode(&mut core_request, workspace.as_ref());
    let launch_id = core_request.launch_id.clone();
    let backend = state.terminal_backend.clone();
    let late_backend = backend.clone();
    let mut create_task =
        tokio::task::spawn_blocking(move || backend.create_session_with_outcome(core_request));
    let outcome = match tokio::time::timeout(WEB_CREATE_DEADLINE, &mut create_task).await {
        Ok(result) => result
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
            .map_err(terminal_operation_error)?,
        Err(_) => {
            if let Some(launch_id) = launch_id.clone() {
                let cancel_backend = state.terminal_backend.clone();
                tokio::spawn(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        cancel_backend.cancel_launch(&launch_id)
                    })
                    .await;
                });
            }
            tokio::spawn(async move {
                if let Ok(Ok(outcome)) = create_task.await {
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = cleanup_late_session(late_backend.as_ref(), outcome);
                    })
                    .await;
                }
            });
            return Err((
                StatusCode::GATEWAY_TIMEOUT,
                format!(
                    "[LAUNCH_TIMEOUT] Terminal launch exceeded {}ms",
                    WEB_CREATE_DEADLINE.as_millis()
                ),
            ));
        }
    };
    let session_id = outcome.session_id;
    let reused_existing = outcome.reused_existing;
    let resolved_model_id = outcome.resolved_model_id;
    // 落库（会话恢复 + 启动历史）一律记「实际用的账号」；后端没报（旧 daemon）才退回请求里点名的。
    let resolved_account_id = outcome
        .resolved_account_id
        .or_else(|| observation_request.provider_account_id.clone());
    observation_request.provider_account_id = resolved_account_id.clone();
    // 供应商同理记「实际用的那一家」：继承来的供应商之后可能换掉，账号 id 只在原来那家有意义。
    // 原生启动（没解析出供应商）保持请求原值。
    let resolved_provider_id = outcome
        .resolved_provider_id
        .or_else(|| observation_request.provider_id.clone());
    observation_request.provider_id = resolved_provider_id.clone();

    // 出生凭证必须在 session id 返回给调用方之前落进 SQLite，否则这条会话在 app
    // 重启后会被 identity-mismatch 永久拦下。fail-closed：写不进去就清掉刚建的会话。
    persist_created_session_or_cleanup(
        state.terminal_backend.as_ref(),
        state.session_restore_service.as_ref(),
        &observation_request,
        &session_id,
        reused_existing,
    )
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;

    if let Some(launch_id) = launch_id.as_deref() {
        let cli_tool = observation_request.effective_cli_tool();
        let mut bound = false;
        for attempt in 0..10 {
            match state.launch_history_service.bind_pty_session(
                launch_id,
                &session_id,
                cli_tool.as_id(),
                resolved_model_id.as_deref(),
                observation_request.provider_id.as_deref(),
                resolved_account_id.as_deref(),
            ) {
                Ok(Some(_)) => {
                    bound = true;
                    break;
                }
                Ok(None) if attempt < 9 => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(
                        launch_id,
                        session_id,
                        cli_tool = cli_tool.as_id(),
                        error = %error,
                        "failed to bind Web PTY to launch history"
                    );
                    break;
                }
            }
        }
        if !bound {
            let runtime_kind = if observation_request.ssh.is_some() {
                "ssh"
            } else if observation_request.wsl.is_some() {
                "wsl"
            } else {
                "local"
            };
            let project_name = launch_project_name(&observation_request.project_path);
            let launch_cwd = if observation_request.ssh.is_some() {
                Some(observation_request.project_path.as_str())
            } else {
                observation_request
                    .workspace_path
                    .as_deref()
                    .or(Some(observation_request.project_path.as_str()))
            };
            if let Err(error) =
                state
                    .launch_history_service
                    .bind_or_add_created_session(CreatedLaunchHistory {
                        launch_id,
                        project_name: &project_name,
                        project_path: &observation_request.project_path,
                        pty_session_id: &session_id,
                        cli_tool: cli_tool.as_id(),
                        runtime_kind,
                        wsl_distro: observation_request
                            .wsl
                            .as_ref()
                            .and_then(|wsl| wsl.distro.as_deref()),
                        workspace_name: observation_request.workspace_name.as_deref(),
                        workspace_path: observation_request.workspace_path.as_deref(),
                        launch_cwd,
                        provider_id: observation_request.provider_id.as_deref(),
                        provider_account_id: resolved_account_id.as_deref(),
                        model_id: resolved_model_id.as_deref(),
                        provider_selection: Some(observation_request.provider_selection.as_str()),
                        launch_profile_id: observation_request.launch_profile_id.as_deref(),
                        workspace_snapshot_id: observation_request.workspace_snapshot_id.as_deref(),
                    })
            {
                tracing::warn!(
                    launch_id,
                    session_id,
                    cli_tool = cli_tool.as_id(),
                    error = %error,
                    "failed to create fallback Web launch history row"
                );
            }
        }
    }

    // 续接：resume id 是我们自己下发的，立刻记到这条启动记录上（来源 issued，CLI hook 之后
    // 报上来的会按优先级覆盖）。否则在 hook 上报前的几秒里，同一对话的下一个续接请求查不到它。
    if let Some(resume_id) = resume_guard
        .as_ref()
        .and(observation_request.resume_id.as_deref())
        .map(str::trim)
    {
        if let Err(error) = state
            .launch_history_service
            .update_resume_session_with_source_by_pty(&session_id, resume_id, "issued")
        {
            tracing::warn!(session_id, error = %error, "failed to record issued resume id");
        }
    }

    Ok((
        StatusCode::CREATED,
        Json(CreateSessionResponse {
            session_id,
            resolved_model_id,
            resolved_account_id,
            resolved_provider_id,
            reused_existing: false,
        }),
    ))
}

/// 这个对话已有 PTY 在跑 → 返回它（不新建）。调用方先登记的、还没绑 PTY 的启动记录顺手删掉，
/// 免得启动历史里多一条永远空着的「续接」。
async fn reuse_live_resume_session(
    state: &AppState,
    cli_tool: &str,
    resume_id: &str,
    request: &CoreCreateSessionRequest,
) -> Result<Option<CreateSessionResponse>, (StatusCode, String)> {
    let backend = state.terminal_backend.clone();
    let history = state.launch_history_service.clone();
    let (cli, resume) = (cli_tool.to_string(), resume_id.to_string());
    let launch_id = request.launch_id.clone();
    tokio::task::spawn_blocking(move || -> Result<Option<CreateSessionResponse>, AppError> {
        let Some(session_id) =
            find_live_session_for_resume(backend.as_ref(), history.as_ref(), &cli, &resume)?
        else {
            return Ok(None);
        };
        if let Some(launch_id) = launch_id.as_deref() {
            if let Ok(Some(record)) = history.find_by_launch_id(launch_id) {
                if record.pty_session_id.is_none() {
                    let _ = history.delete(record.id);
                }
            }
        }
        tracing::info!(
            session_id,
            resume_id = resume,
            cli_tool = cli,
            "resume request reused the conversation's live PTY instead of spawning a duplicate"
        );
        Ok(Some(CreateSessionResponse {
            session_id,
            resolved_model_id: None,
            resolved_account_id: None,
            resolved_provider_id: None,
            reused_existing: true,
        }))
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .map_err(terminal_operation_error)
}

/// DELETE /api/launches/:launch_id — cancel an in-flight launch.
pub async fn cancel_launch(
    State(state): State<AppState>,
    Path(launch_id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    let backend = state.terminal_backend.clone();
    tokio::task::spawn_blocking(move || backend.cancel_launch(&launch_id))
        .await
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(terminal_operation_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareClaudeRelaunchBody {
    #[serde(default)]
    pub resume_ids: Vec<String>,
}

/// POST /api/sessions/prepare-claude-relaunch — 「重启并续接」前把 transcript 复制到当前账号
pub async fn prepare_claude_relaunch(
    State(state): State<AppState>,
    Json(body): Json<PrepareClaudeRelaunchBody>,
) -> Result<
    Json<cc_panes_core::services::claude_account_migration::PrepareClaudeRelaunchResult>,
    (StatusCode, String),
> {
    let account_dirs = state.settings_service.get_settings().account_dirs;
    tokio::task::spawn_blocking(move || {
        cc_panes_core::services::claude_account_migration::prepare_claude_relaunch(
            &account_dirs,
            &body.resume_ids,
        )
    })
    .await
    .map(Json)
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// GET /api/sessions — list all active sessions
pub async fn list_sessions(
    State(state): State<AppState>,
) -> Result<Json<Vec<SessionStatusInfo>>, (StatusCode, String)> {
    let statuses = state.terminal_backend.get_all_status().map_err(|e| {
        tracing::error!(error = %e, "Failed to get sessions");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to list sessions".to_string(),
        )
    })?;

    Ok(Json(statuses))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveByResumeQuery {
    pub cli_tool: String,
    pub resume_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveByResumeResponse {
    pub session_id: Option<String>,
}

/// `GET /api/sessions/live-by-resume?cliTool=&resumeId=` — 这个对话还有 PTY 在跑就给出它（不论有没有标签）。
pub async fn live_session_by_resume(
    State(state): State<AppState>,
    Query(query): Query<LiveByResumeQuery>,
) -> Result<Json<LiveByResumeResponse>, (StatusCode, String)> {
    let resume_id = query.resume_id.trim().to_string();
    let cli_tool = query.cli_tool.trim().to_ascii_lowercase();
    if resume_id.is_empty() || cli_tool.is_empty() || cli_tool == "none" {
        return Ok(Json(LiveByResumeResponse { session_id: None }));
    }
    let backend = state.terminal_backend.clone();
    let history = state.launch_history_service.clone();
    let session_id = tokio::task::spawn_blocking(move || {
        find_live_session_for_resume(backend.as_ref(), history.as_ref(), &cli_tool, &resume_id)
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .map_err(terminal_operation_error)?;
    Ok(Json(LiveByResumeResponse { session_id }))
}

pub async fn get_adoption_snapshot(
    State(state): State<AppState>,
) -> Result<Json<TerminalAdoptionSnapshot>, (StatusCode, String)> {
    state
        .terminal_backend
        .adoption_snapshot()
        .map(Json)
        .map_err(terminal_operation_error)
}

/// `POST /api/sessions/:id/adopt` 的请求体。整个 body 与各字段都可缺失（旧前端发 `{}`）。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptSessionRequest {
    /// 强制抢回写权限（用户确认后）：无视另一个实例仍持有的租约。
    #[serde(default)]
    pub force: bool,
}

/// 手动解析请求体：空 body / 无 Content-Type 一律按缺省处理（旧客户端可能什么都不带），
/// 只有「非空且不是合法 JSON」才 400。`Json` 提取器会把缺 Content-Type 判成 415/400。
fn parse_adopt_body(body: &[u8]) -> Result<AdoptSessionRequest, (StatusCode, String)> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(AdoptSessionRequest::default());
    }
    serde_json::from_slice(body).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            format!("invalid adopt body: {error}"),
        )
    })
}

/// 强制抢占会把另一个实例（多半是用户本人的桌面端）打成只读，只对本机来源默认放行；
/// 远程来源（浏览器 / 手机，含 Tailscale Serve 转发）需在设置里显式开启。
/// 缺失来源标记按远程处理（与 `read_only_guard` 同口径，fail-safe）。
fn ensure_force_adopt_allowed(
    origin: Option<RequestOrigin>,
    allow_remote: bool,
) -> Result<(), (StatusCode, String)> {
    if origin == Some(RequestOrigin::Local) || allow_remote {
        return Ok(());
    }
    Err((
        StatusCode::FORBIDDEN,
        AppError::coded(
            FORCE_ADOPT_REMOTE_DENIED,
            "force-adopting a terminal from a remote client is disabled; enable it in Web access settings",
        )
        .to_string(),
    ))
}

pub async fn adopt_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    origin: Option<Extension<RequestOrigin>>,
    body: Bytes,
) -> Result<Json<bool>, (StatusCode, String)> {
    let force = parse_adopt_body(&body)?.force;
    if force {
        let allow_remote = state
            .settings_service
            .get_settings()
            .web_access
            .allow_remote_force_adopt;
        ensure_force_adopt_allowed(origin.map(|Extension(origin)| origin), allow_remote)?;
    }
    let granted = if force {
        state.terminal_backend.force_adopt_session(&id)
    } else {
        state.terminal_backend.adopt_session(&id)
    }
    .map_err(terminal_operation_error)?;
    if !granted || !state.terminal_backend.claims_supported() {
        return Ok(Json(granted));
    }
    let snapshot = match state.terminal_backend.adoption_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let _ = state.terminal_backend.release_session(&id);
            return Err(terminal_operation_error(error));
        }
    };
    let Some(owner) = snapshot.owner_instance_id else {
        let _ = state.terminal_backend.release_session(&id);
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "daemon claim snapshot omitted owner instance id".to_string(),
        ));
    };
    if let Err(error) = state
        .session_restore_service
        .transfer_observation_owner(&id, &owner)
    {
        let _ = state.terminal_backend.release_session(&id);
        return Err((StatusCode::INTERNAL_SERVER_ERROR, error));
    }
    Ok(Json(true))
}

pub async fn release_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .terminal_backend
        .release_session(&id)
        .map_err(terminal_operation_error)?;
    Ok(StatusCode::NO_CONTENT)
}

/// GET /api/sessions/:id/status — get a terminal session status
pub async fn get_session_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionStatusInfo>, (StatusCode, String)> {
    let status = state
        .terminal_backend
        .get_session_status(&id)
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to get session status");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to get session status".to_string(),
            )
        })?;

    status
        .map(Json)
        .ok_or((StatusCode::NOT_FOUND, "Session not found".to_string()))
}

/// POST /api/sessions/:id/resize — resize terminal
pub async fn resize_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ResizeRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .terminal_backend
        .resize(&id, req.cols, req.rows)
        .map_err(terminal_operation_error)?;

    Ok(StatusCode::NO_CONTENT)
}

/// POST /api/sessions/:id/write — write raw terminal input
pub async fn write_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<WriteRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    tracing::debug!(
        session_id = %id,
        input = %summarize_terminal_input(&req.data),
        "terminal-input.trace web.write_session"
    );
    let write = if req.source.as_deref() == Some("system") {
        state.terminal_backend.write_reply(&id, &req.data)
    } else {
        state.terminal_backend.write(&id, &req.data)
    };
    write.map_err(terminal_operation_error)?;

    Ok(StatusCode::NO_CONTENT)
}

/// POST /api/sessions/:id/submit — submit text followed by Enter
pub async fn submit_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SubmitRequest>,
) -> Result<StatusCode, (StatusCode, String)> {
    state
        .terminal_backend
        .submit_text_to_session(&id, &req.text)
        .map_err(terminal_operation_error)?;

    Ok(StatusCode::NO_CONTENT)
}

/// GET /api/sessions/:id/output — read recent plain-text terminal output
pub async fn get_session_output(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<OutputQuery>,
) -> Result<Json<SessionOutput>, (StatusCode, String)> {
    let lines = query.lines.unwrap_or(0);
    let output = state
        .terminal_backend
        .get_session_output(&id, lines)
        .map_err(|e| {
            tracing::error!(session_id = id, error = %e, "Failed to read output");
            (StatusCode::NOT_FOUND, "Session not found".to_string())
        })?;

    Ok(Json(output))
}

/// GET /api/sessions/:id/snapshot — read raw VT replay snapshot for attach
pub async fn get_session_snapshot(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Option<TerminalReplaySnapshot>>, (StatusCode, String)> {
    let snapshot = state
        .terminal_backend
        .get_session_replay_snapshot(&id)
        .map_err(|e| {
            tracing::error!(session_id = id, error = %e, "Failed to read replay snapshot");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to read replay snapshot".to_string(),
            )
        })?;

    match snapshot {
        Some(snapshot) => Ok(Json(Some(snapshot))),
        None => Err((StatusCode::NOT_FOUND, "Session not found".to_string())),
    }
}

type RecoveryHttpError = (StatusCode, Json<serde_json::Value>);

fn recovery_error(status: StatusCode, code: &str, message: &str) -> RecoveryHttpError {
    (
        status,
        Json(serde_json::json!({ "code": code, "message": message })),
    )
}

fn read_recovery_snapshot(
    backend: &dyn TerminalBackend,
    session_id: &str,
) -> AppResult<Option<TerminalRecoverySnapshot>> {
    match backend.get_session_recovery_snapshot(session_id) {
        Ok(recovery) => Ok(recovery),
        // 旧 daemon / 不支持 checkpoint 的后端：回落旧快照，包成无 seq 的纯 delta 形状
        // （endSeq=0、epoch="0"，客户端据此走旧路径）。与桌面端 IPC 命令同语义。
        Err(error)
            if error.code() == Some("CHECKPOINT_UNSUPPORTED")
                || error.to_string().contains("checkpoint not supported") =>
        {
            Ok(backend
                .get_session_replay_snapshot(session_id)?
                .map(|snapshot| TerminalRecoverySnapshot {
                    checkpoint: None,
                    delta: snapshot.data,
                    buffer_mode: snapshot.buffer_mode,
                    end_seq: 0,
                    checkpoint_epoch: 0,
                    delta_geometry: None,
                    delta_resizes: Vec::new(),
                }))
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryQuery {
    /// 只要 delta 的最后这么多 UTF-16 码元（手机端用）。照片过旧时 delta 可达数 MB，
    /// 手机下载 + 从头重放要好几秒；它只保留几千行回滚，更早的字节本来就会被丢掉。
    pub max_delta: Option<usize>,
    /// 客户端已同步到的流序号（UTF-8 字节）与所属 epoch：还接得上时只回其后的增量。
    pub since_seq: Option<u64>,
    pub epoch: Option<String>,
}

/// 客户端缓存还接得上（同一 epoch、序号仍在保留窗口内、落在字符边界、增量不超过 `max_utf16`）时，
/// 把快照改成「`since` 之后的增量」：丢照片、起点网格取 `since` 处生效的网格、resize 偏移平移。
/// 返回是否改写。序号按 UTF-8 字节计（与输出帧 endSeq 同口径），delta 恰好是 [end_seq − len, end_seq)。
pub(crate) fn apply_since(
    snapshot: &mut TerminalRecoverySnapshot,
    since: u64,
    epoch: u64,
    max_utf16: Option<usize>,
) -> bool {
    if snapshot.checkpoint_epoch != epoch || since > snapshot.end_seq {
        return false;
    }
    let len = snapshot.delta.len() as u64;
    let Some(start) = snapshot.end_seq.checked_sub(len) else {
        return false;
    };
    if since < start {
        return false;
    }
    let cut_byte = (since - start) as usize;
    if !snapshot.delta.is_char_boundary(cut_byte) {
        return false;
    }
    let tail = &snapshot.delta[cut_byte..];
    if max_utf16.is_some_and(|max| tail.encode_utf16().count() > max) {
        return false;
    }
    let cut_units = snapshot.delta[..cut_byte].encode_utf16().count() as u64;
    let mut geometry = snapshot.delta_geometry.or_else(|| {
        snapshot.checkpoint.as_ref().map(|cp| TerminalGeometry {
            cols: cp.cols,
            rows: cp.rows,
        })
    });
    let mut kept = Vec::new();
    for mark in snapshot.delta_resizes.drain(..) {
        if mark.offset <= cut_units {
            geometry = Some(TerminalGeometry {
                cols: mark.cols,
                rows: mark.rows,
            });
        } else {
            kept.push(cc_panes_core::models::TerminalDeltaResize {
                offset: mark.offset - cut_units,
                ..mark
            });
        }
    }
    snapshot.delta = tail.to_string();
    snapshot.delta_resizes = kept;
    snapshot.delta_geometry = geometry;
    snapshot.checkpoint = None;
    true
}

/// 截断前补的 SGR 复位：从流中间开始时上一段的颜色 / 粗体可能还没关。
const TRIM_PREFIX: &str = "\u{1b}[0m";

/// delta 超过 `max_utf16` 时只留尾部：从截断点后的第一个换行之后开始（不切在转义序列中间），
/// 丢掉照片（它对应的是截掉的那段之前的画面），起点网格取截断点处生效的网格，resize 偏移平移。
/// `end_seq` 不变——实时流仍从快照末尾接续。
pub(crate) fn trim_recovery_delta(snapshot: &mut TerminalRecoverySnapshot, max_utf16: usize) {
    let total: usize = snapshot.delta.encode_utf16().count();
    if total <= max_utf16 {
        return;
    }
    let want = total - max_utf16;
    let mut units = 0usize;
    let mut cut_byte = snapshot.delta.len();
    let mut cut_units = total;
    let mut passed_want = false;
    for (byte, ch) in snapshot.delta.char_indices() {
        if passed_want && ch == '\n' {
            cut_byte = byte + 1;
            cut_units = units + 1;
            break;
        }
        units += ch.len_utf16();
        if units >= want {
            passed_want = true;
        }
    }
    let mut geometry = snapshot.delta_geometry;
    let mut kept = Vec::new();
    for mark in snapshot.delta_resizes.drain(..) {
        if (mark.offset as usize) <= cut_units {
            geometry = Some(TerminalGeometry {
                cols: mark.cols,
                rows: mark.rows,
            });
        } else {
            let shift = TRIM_PREFIX.encode_utf16().count() as u64;
            kept.push(cc_panes_core::models::TerminalDeltaResize {
                offset: mark.offset - cut_units as u64 + shift,
                ..mark
            });
        }
    }
    snapshot.delta = format!("{TRIM_PREFIX}{}", &snapshot.delta[cut_byte..]);
    snapshot.delta_resizes = kept;
    snapshot.delta_geometry = geometry.or_else(|| {
        snapshot.checkpoint.as_ref().map(|cp| TerminalGeometry {
            cols: cp.cols,
            rows: cp.rows,
        })
    });
    snapshot.checkpoint = None;
}

/// GET /api/sessions/:id/recovery-snapshot — checkpoint+delta 恢复快照（带 endSeq）
///
/// 会话不存在返回结构化 404 `{"code":"NOT_FOUND"}`，与"旧服务缺路由"的裸 404 区分。
/// epoch 以十进制字符串下发（超出 JS 安全整数）。
pub async fn get_session_recovery_snapshot(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<RecoveryQuery>,
) -> Result<Json<RecoverySnapshotDto>, RecoveryHttpError> {
    let backend = state.terminal_backend.clone();
    let session_id = id.clone();
    let recovery =
        tokio::task::spawn_blocking(move || read_recovery_snapshot(backend.as_ref(), &session_id))
            .await
            .map_err(|e| {
                tracing::error!(session_id = id, error = %e, "recovery snapshot task failed");
                recovery_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL",
                    "Failed to read recovery snapshot",
                )
            })?
            .map_err(|e| {
                tracing::error!(session_id = id, error = %e, "Failed to read recovery snapshot");
                recovery_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL",
                    "Failed to read recovery snapshot",
                )
            })?;

    recovery
        .map(|mut snapshot| {
            let since = match (
                query.since_seq,
                query.epoch.as_deref().map(str::parse::<u64>),
            ) {
                (Some(since), Some(Ok(epoch)))
                    if apply_since(&mut snapshot, since, epoch, query.max_delta) =>
                {
                    Some(since)
                }
                _ => None,
            };
            if since.is_none() {
                if let Some(max) = query.max_delta {
                    trim_recovery_delta(&mut snapshot, max);
                }
            }
            let mut dto = RecoverySnapshotDto::from(snapshot);
            dto.since_seq = since;
            Json(dto)
        })
        .ok_or_else(|| recovery_error(StatusCode::NOT_FOUND, "NOT_FOUND", "Session not found"))
}

#[derive(Deserialize)]
pub struct KillQuery {
    reason: Option<String>,
}

/// DELETE /api/sessions/:id — kill terminal session
pub async fn kill_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    device: Option<Extension<DeviceTokenAuth>>,
    Query(query): Query<KillQuery>,
) -> Result<StatusCode, (StatusCode, String)> {
    // Only paired desktops can report these UI actions. The reason controls
    // mirrored tab handling, never authorization or PTY lease checks. Backend
    // sources (MCP, reaper and launch timeout) cannot be asserted by clients.
    let result = match (device, KillReason::parse(query.reason.as_deref())) {
        (
            Some(_),
            reason @ (KillReason::UserClose | KillReason::Relaunch | KillReason::OrphanReclaim),
        ) => state.terminal_backend.kill_with_reason(&id, reason),
        _ => state.terminal_backend.kill(&id),
    };
    result.map_err(terminal_operation_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use cc_panes_core::{
        models::{SavedSession, TerminalBufferMode, WslLaunchInfo},
        services::{
            terminal_service::SessionStatus, FileSystemService, HistoryService,
            LaunchHistoryService, LayoutSnapshotService, McpConfigService, PlanService,
            ProcessMonitorService, ProjectService, ProviderService, RunnerService,
            SessionRestoreService, SettingsService, SharedMcpService, SpecService,
            SshCredentialService, SshMachineService, TaskBindingService, TerminalBackend,
            TodoService, WorkspaceService, WorktreeService,
        },
        utils::{error::AppError, AppPaths, AppResult},
    };
    use serde_json::json;

    use super::*;
    use crate::ws_emitter::WsEmitter;

    #[derive(Default)]
    struct MockTerminalBackend {
        created: Mutex<Vec<CoreCreateSessionRequest>>,
        created_session_id: Mutex<Option<String>>,
        resolved_model_id: Mutex<Option<String>>,
        resolved_account_id: Mutex<Option<String>>,
        resolved_provider_id: Mutex<Option<String>>,
        create_error: Mutex<Option<AppError>>,
        writes: Mutex<Vec<(String, String)>>,
        submits: Mutex<Vec<(String, String)>>,
        resizes: Mutex<Vec<(String, u16, u16)>>,
        kills: Mutex<Vec<String>>,
        kill_reasons: Mutex<Vec<KillReason>>,
        kill_error: Mutex<Option<AppError>>,
        output_requests: Mutex<Vec<(String, usize)>>,
        snapshot_requests: Mutex<Vec<String>>,
        /// None = 走 trait 默认实现（不支持 checkpoint）；Some(v) = 返回 Ok(v)。
        recovery: Mutex<Option<Option<TerminalRecoverySnapshot>>>,
        claims_supported: bool,
        adoption_snapshot_error: Mutex<Option<AppError>>,
        adoption_owner: Mutex<Option<String>>,
        adopted: Mutex<Vec<String>>,
        force_adopted: Mutex<Vec<String>>,
        releases: Mutex<Vec<String>>,
        provenance: Mutex<Option<cc_panes_core::models::TerminalSessionProvenance>>,
    }

    impl TerminalBackend for MockTerminalBackend {
        fn create_session(&self, request: CoreCreateSessionRequest) -> AppResult<String> {
            self.created.lock().unwrap().push(request);
            if let Some(error) = self.create_error.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(self
                .created_session_id
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| "created-session".to_string()))
        }

        fn create_session_with_outcome(
            &self,
            request: CoreCreateSessionRequest,
        ) -> AppResult<CreateSessionOutcome> {
            let expected_session_id = request.expected_saved_session_id.clone();
            let requested_model_id = request.model_id.clone();
            let session_id = self.create_session(request)?;
            Ok(CreateSessionOutcome {
                reused_existing: expected_session_id.as_deref() == Some(session_id.as_str()),
                session_id,
                resolved_model_id: self
                    .resolved_model_id
                    .lock()
                    .unwrap()
                    .clone()
                    .or(requested_model_id),
                resolved_account_id: self.resolved_account_id.lock().unwrap().clone(),
                resolved_provider_id: self.resolved_provider_id.lock().unwrap().clone(),
            })
        }

        fn write(&self, session_id: &str, data: &str) -> AppResult<()> {
            self.writes
                .lock()
                .unwrap()
                .push((session_id.to_string(), data.to_string()));
            Ok(())
        }

        fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
            self.submits
                .lock()
                .unwrap()
                .push((session_id.to_string(), text.to_string()));
            Ok(())
        }

        fn resize(&self, session_id: &str, cols: u16, rows: u16) -> AppResult<()> {
            self.resizes
                .lock()
                .unwrap()
                .push((session_id.to_string(), cols, rows));
            Ok(())
        }

        fn kill(&self, session_id: &str) -> AppResult<()> {
            self.kill_with_reason(session_id, KillReason::Unknown)
        }

        fn kill_with_reason(&self, session_id: &str, reason: KillReason) -> AppResult<()> {
            self.kills.lock().unwrap().push(session_id.to_string());
            self.kill_reasons.lock().unwrap().push(reason);
            if let Some(error) = self.kill_error.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(())
        }

        fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
            Ok(vec![SessionStatusInfo {
                session_id: "session-1".to_string(),
                status: SessionStatus::Idle,
                last_output_at: 100,
                pid: Some(42),
                exit_code: None,
                current_tool_name: None,
                current_tool_use_id: None,
                current_tool_summary: None,
                updated_at: 120,
                osc_progress: None,
                resource_policy: None,
                job_memory_warning: None,
                runtime_kind: None,
                wsl_distro: None,
                heavy_queue: None,
            }])
        }

        fn get_session_status(&self, session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
            Ok(self
                .get_all_status()?
                .into_iter()
                .find(|status| status.session_id == session_id))
        }

        fn get_session_output(&self, session_id: &str, lines: usize) -> AppResult<SessionOutput> {
            self.output_requests
                .lock()
                .unwrap()
                .push((session_id.to_string(), lines));
            Ok(SessionOutput {
                exited: None,
                retained: None,
                session_id: session_id.to_string(),
                lines: vec!["ready".to_string()],
            })
        }

        fn get_session_replay_snapshot(
            &self,
            session_id: &str,
        ) -> AppResult<Option<TerminalReplaySnapshot>> {
            self.snapshot_requests
                .lock()
                .unwrap()
                .push(session_id.to_string());
            Ok(Some(TerminalReplaySnapshot {
                data: "\u{1b}[2J".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
            }))
        }

        fn get_session_recovery_snapshot(
            &self,
            _session_id: &str,
        ) -> AppResult<Option<TerminalRecoverySnapshot>> {
            match self.recovery.lock().unwrap().clone() {
                Some(recovery) => Ok(recovery),
                None => Err(AppError::from("checkpoint not supported by this backend")),
            }
        }

        fn adopt_session(&self, session_id: &str) -> AppResult<bool> {
            self.adopted.lock().unwrap().push(session_id.to_string());
            Ok(true)
        }

        fn force_adopt_session(&self, session_id: &str) -> AppResult<bool> {
            self.force_adopted
                .lock()
                .unwrap()
                .push(session_id.to_string());
            Ok(true)
        }

        fn release_session(&self, session_id: &str) -> AppResult<()> {
            self.releases.lock().unwrap().push(session_id.to_string());
            Ok(())
        }

        fn claims_supported(&self) -> bool {
            self.claims_supported
        }

        fn session_provenance(
            &self,
            _session_id: &str,
        ) -> AppResult<Option<cc_panes_core::models::TerminalSessionProvenance>> {
            Ok(self.provenance.lock().unwrap().clone())
        }

        fn adoption_snapshot(&self) -> AppResult<TerminalAdoptionSnapshot> {
            if let Some(error) = self.adoption_snapshot_error.lock().unwrap().clone() {
                return Err(error);
            }
            Ok(TerminalAdoptionSnapshot {
                claims_supported: self.claims_supported,
                daemon_generation: Some(100),
                owner_instance_id: self.adoption_owner.lock().unwrap().clone(),
                captured_at_ms: 200,
                complete: true,
                sessions: self.get_all_status()?,
                claims: std::collections::HashMap::new(),
                provenance: std::collections::HashMap::new(),
            })
        }
    }

    fn test_state(backend: Arc<MockTerminalBackend>) -> AppState {
        test_state_and_db(backend).0
    }

    fn test_state_and_db(
        backend: Arc<MockTerminalBackend>,
    ) -> (AppState, Arc<cc_panes_core::repository::Database>) {
        fn test_dir(name: &str) -> String {
            let millis = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock")
                .as_millis();
            let path = std::env::temp_dir().join(format!("cc-panes-web-terminal-{name}-{millis}"));
            std::fs::create_dir_all(&path).expect("create temp dir");
            path.to_string_lossy().to_string()
        }

        let app_paths = Arc::new(AppPaths::new(Some(test_dir("terminal-state"))));
        let database = Arc::new(cc_panes_core::repository::Database::new_fallback().expect("db"));
        let project_repo = Arc::new(cc_panes_core::repository::ProjectRepository::new(
            database.clone(),
        ));
        let todo_repo = Arc::new(cc_panes_core::repository::TodoRepository::new(
            database.clone(),
        ));
        let spec_repo = Arc::new(cc_panes_core::repository::SpecRepository::new(
            database.clone(),
        ));
        let task_binding_repo = Arc::new(cc_panes_core::repository::TaskBindingRepository::new(
            database.clone(),
        ));
        let history_repo = Arc::new(cc_panes_core::repository::HistoryRepository::new(
            database.clone(),
        ));
        let runner_repo = Arc::new(cc_panes_core::repository::RunnerRepository::new(
            database.clone(),
        ));
        let usage_stats_repo = Arc::new(cc_panes_core::repository::UsageStatsRepository::new(
            database.clone(),
        ));
        let todo_service = Arc::new(TodoService::new(todo_repo));
        let process_monitor_service = Arc::new(ProcessMonitorService::new());
        let launch_history_service = Arc::new(LaunchHistoryService::new(history_repo));
        let launch_profile_service = Arc::new(
            cc_panes_core::services::LaunchProfileService::new_with_external_skill_registry(
                app_paths.launch_profiles_path(),
                Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
                    Arc::new(cc_cli_adapters::CliToolRegistry::new()),
                )),
            ),
        );
        let usage_stats_service = Arc::new(cc_panes_core::services::UsageStatsService::new(
            usage_stats_repo,
            launch_history_service.clone(),
        ));
        let memory_service =
            Arc::new(cc_panes_core::services::MemoryService::new_memory().expect("memory"));
        let ssh_machine_service = Arc::new(SshMachineService::new(
            app_paths.data_dir().join("ssh-machines.json"),
            Arc::new(SshCredentialService::new_memory()),
        ));
        let state = AppState {
            terminal_backend: backend,
            workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
            project_service: Arc::new(ProjectService::new(project_repo)),
            provider_service: Arc::new(ProviderService::new(app_paths.providers_path())),
            settings_service: Arc::new(SettingsService::new_with_config_path(
                app_paths.data_dir().join("config.toml"),
            )),
            filesystem_service: Arc::new(FileSystemService::new()),
            todo_service: todo_service.clone(),
            spec_service: Arc::new(SpecService::new(spec_repo, todo_service)),
            task_verification_service: Arc::new(
                cc_panes_core::services::TaskVerificationService::new(
                    app_paths.data_dir().to_path_buf(),
                    Arc::new(TaskBindingService::new(task_binding_repo.clone())),
                ),
            ),
            fork_review_service: Arc::new(cc_panes_core::services::ForkReviewService::new(
                app_paths.data_dir().to_path_buf(),
            )),
            task_binding_service: Arc::new(TaskBindingService::new(task_binding_repo)),
            launch_history_service,
            layout_snapshot_service: Arc::new(LayoutSnapshotService::new(database.clone())),
            launch_profile_service,
            quick_command_service: Arc::new(cc_panes_core::services::QuickCommandService::new(
                app_paths.quick_commands_path(),
            )),
            memory_service,
            ssh_machine_service,
            session_restore_service: Arc::new(SessionRestoreService::new(
                database.clone(),
                app_paths.clone(),
            )),
            history_service: Arc::new(HistoryService::new()),
            worktree_service: Arc::new(WorktreeService::new()),
            runner_service: Arc::new(RunnerService::new(
                runner_repo,
                process_monitor_service.clone(),
            )),
            process_monitor_service,
            project_cli_hooks_service: Arc::new(
                cc_panes_core::services::ProjectCliHooksService::new(Arc::new(
                    cc_cli_adapters::CliToolRegistry::new(),
                )),
            ),
            journal_service: Arc::new(cc_panes_core::services::JournalService::new(
                app_paths.workspaces_dir(),
            )),
            cli_registry: Arc::new(cc_cli_adapters::CliToolRegistry::new()),
            mcp_config_service: Arc::new(McpConfigService::new()),
            shared_mcp_service: Arc::new(SharedMcpService::new(&app_paths)),
            skill_service: Arc::new(cc_panes_core::services::SkillService::new()),
            plan_service: Arc::new(PlanService::new(
                app_paths.clone(),
                Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
            )),
            external_skill_registry: Arc::new(cc_panes_core::services::ExternalSkillRegistry::new(
                Arc::new(cc_cli_adapters::CliToolRegistry::new()),
            )),
            user_skill_service: Arc::new(cc_panes_core::services::UserSkillService::new(
                app_paths.user_skills_dir(),
            )),
            skill_library_service: Arc::new(cc_panes_core::services::SkillLibraryService::new(
                &app_paths, None,
            )),
            usage_stats_service,
            session_index_service: crate::state::test_session_index_service(
                app_paths.workspaces_dir(),
            ),
            ws_emitter: Arc::new(WsEmitter::new()),
            web_auth: Arc::new(crate::web_auth::WebAuthStore::default()),
            default_cwd: "/default/project".to_string(),
            output_mode: crate::state::TerminalOutputMode::Emitter,
            acp_host: std::sync::Arc::new(crate::routes::acp::AcpHost::unavailable()),
            db_access: Default::default(),
            data_db_guard: Default::default(),
        };
        (state, database)
    }

    #[tokio::test]
    async fn create_session_maps_web_request_to_core_backend() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());

        let request = CreateSessionRequest {
            core: PartialCreateSessionRequest {
                project_path: Some("/repo".to_string()),
                cols: Some(100),
                rows: Some(40),
                cli_tool: CliTool::Codex,
                provider_id: Some("provider-1".to_string()),
                provider_selection: LaunchProviderSelection::Explicit,
                skip_mcp: true,
                initial_prompt: Some("inspect".to_string()),
                ..Default::default()
            },
            cwd: None,
            force_new: false,
        };

        let (status, Json(response)) = create_session(State(state), Json(request))
            .await
            .expect("create session");

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(response.session_id, "created-session");
        let created = backend.created.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].project_path, "/repo");
        assert_eq!(created[0].cols, 100);
        assert_eq!(created[0].rows, 40);
        assert_eq!(created[0].cli_tool, CliTool::Codex);
        assert_eq!(created[0].provider_id.as_deref(), Some("provider-1"));
        assert_eq!(
            created[0].provider_selection,
            LaunchProviderSelection::Explicit
        );
        assert!(created[0].skip_mcp);
        assert_eq!(created[0].initial_prompt.as_deref(), Some("inspect"));
    }

    #[tokio::test]
    async fn create_session_binds_resolved_model_to_launch_history() {
        let backend = Arc::new(MockTerminalBackend::default());
        *backend.resolved_model_id.lock().unwrap() = Some("provider-default".to_string());
        *backend.resolved_account_id.lock().unwrap() = Some("work".to_string());
        *backend.resolved_provider_id.lock().unwrap() = Some("provider-a".to_string());
        let state = test_state(backend);
        state
            .launch_history_service
            .add(
                "launch-model",
                "Project",
                "/repo",
                "claude",
                "local",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .expect("seed launch history");

        let request = CreateSessionRequest {
            core: PartialCreateSessionRequest {
                launch_cwd: None,
                launch_id: Some("launch-model".to_string()),
                project_path: Some("/repo".to_string()),
                cli_tool: CliTool::Claude,
                // 供应商是继承来的：请求里没点名
                provider_id: None,
                ..Default::default()
            },
            cwd: None,
            force_new: false,
        };

        let (_, Json(response)) = create_session(State(state.clone()), Json(request))
            .await
            .expect("create session");
        assert_eq!(response.resolved_account_id.as_deref(), Some("work"));
        assert_eq!(response.resolved_provider_id.as_deref(), Some("provider-a"));

        let record = state
            .launch_history_service
            .find_by_launch_id("launch-model")
            .expect("find launch history")
            .expect("launch history row");
        assert_eq!(record.pty_session_id.as_deref(), Some("created-session"));
        assert_eq!(record.model_id.as_deref(), Some("provider-default"));
        // 请求没点名账号，历史里记的是后端解析出的那个
        assert_eq!(record.provider_account_id.as_deref(), Some("work"));
        // 供应商同理：记的是解析后实际用的那一家，不是请求里的空值
        assert_eq!(record.provider_id.as_deref(), Some("provider-a"));
    }

    fn restore_test_provenance() -> cc_panes_core::models::TerminalSessionProvenance {
        cc_panes_core::models::TerminalSessionProvenance {
            session_id: "session-1".to_string(),
            daemon_generation: 42,
            birth_nonce: "birth-1".to_string(),
            origin_instance_id: Some("instance-old".to_string()),
            origin_layout_id: Some("layout-origin".to_string()),
            origin_tab_id: Some("tab-origin".to_string()),
            origin_terminal_pane_id: Some("leaf-origin".to_string()),
            project_path: "/repo".to_string(),
            runtime_kind: "local".to_string(),
            cli_tool: "codex".to_string(),
            resume_id: Some("resume-1".to_string()),
            created_at_ms: 1,
        }
    }

    fn reused_session_request() -> CreateSessionRequest {
        CreateSessionRequest {
            core: PartialCreateSessionRequest {
                project_path: Some("/repo".to_string()),
                cols: Some(80),
                rows: Some(24),
                cli_tool: CliTool::Codex,
                resume_id: Some("resume-1".to_string()),
                origin_layout_id: Some("layout-current".to_string()),
                origin_tab_id: Some("tab-current".to_string()),
                origin_terminal_pane_id: Some("leaf-current".to_string()),
                expected_saved_session_id: Some("session-1".to_string()),
                ..Default::default()
            },
            cwd: None,
            force_new: false,
        }
    }

    #[tokio::test]
    async fn reused_session_keeps_existing_layout_observation() {
        let provenance = restore_test_provenance();
        let backend = Arc::new(MockTerminalBackend {
            created_session_id: Mutex::new(Some("session-1".to_string())),
            claims_supported: true,
            provenance: Mutex::new(Some(provenance.clone())),
            ..Default::default()
        });
        let state = test_state(backend.clone());
        let original_request: CoreCreateSessionRequest = serde_json::from_value(json!({
            "projectPath": "/repo",
            "cols": 80,
            "rows": 24,
            "cliTool": "codex",
            "resumeId": "resume-1"
        }))
        .expect("original request");
        let original = SavedSession::from_creation(&original_request, &provenance)
            .expect("original observation");
        state
            .session_restore_service
            .save_initial_observation(&original)
            .expect("save original observation");

        let (_, Json(response)) =
            create_session(State(state.clone()), Json(reused_session_request()))
                .await
                .expect("reuse session");

        assert_eq!(response.session_id, "session-1");
        let saved = state
            .session_restore_service
            .load_sessions()
            .expect("load sessions")
            .into_iter()
            .find(|session| session.session_id == "session-1")
            .expect("saved session");
        assert_eq!(saved.layout_id.as_deref(), Some("layout-origin"));
        assert_eq!(saved.tab_id, "tab-origin");
        assert_eq!(saved.terminal_pane_id.as_deref(), Some("leaf-origin"));
        assert!(backend.kills.lock().unwrap().is_empty());
        assert!(backend.releases.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn reused_session_persistence_failure_releases_without_killing_pty() {
        let backend = Arc::new(MockTerminalBackend {
            created_session_id: Mutex::new(Some("session-1".to_string())),
            claims_supported: true,
            provenance: Mutex::new(Some(restore_test_provenance())),
            ..Default::default()
        });
        let (state, database) = test_state_and_db(backend.clone());
        database
            .connection()
            .expect("database connection")
            .execute_batch("DROP TABLE terminal_session_provenance")
            .expect("drop provenance table");

        let error = match create_session(State(state), Json(reused_session_request())).await {
            Ok(_) => panic!("persistence failure must be returned"),
            Err(error) => error,
        };

        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            backend.releases.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
        assert!(backend.kills.lock().unwrap().is_empty());
    }

    /// 未知 CLI id 经 flatten 进来的实时启动请求也必须报错，不能回落到 Claude
    /// （旧 daemon 收到新 UI 的新 CLI 时的场景）；老客户端只发 launchClaude 仍然可用。
    #[test]
    fn create_session_request_rejects_unknown_cli_tool() {
        let error = serde_json::from_value::<super::CreateSessionRequest>(serde_json::json!({
            "projectPath": "/tmp/project",
            "launchClaude": true,
            "cliTool": "some-future-cli",
        }))
        .err()
        .expect("unknown cliTool must be rejected")
        .to_string();
        assert!(
            error.contains("unknown CLI tool 'some-future-cli'"),
            "{error}"
        );

        let legacy = serde_json::from_value::<super::CreateSessionRequest>(serde_json::json!({
            "projectPath": "/tmp/project",
            "launchClaude": true,
        }))
        .expect("legacy launchClaude request");
        assert_eq!(legacy.core.cli_tool, super::CliTool::None);
        assert!(legacy.core.launch_claude);
    }

    #[tokio::test]
    async fn create_session_accepts_prompt_alias_and_cwd_fallback() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());
        let request: CreateSessionRequest = serde_json::from_value(json!({
            "cwd": "/legacy/cwd",
            "prompt": "run this",
            "cols": 88,
            "rows": 22
        }))
        .expect("deserialize request");

        let _response = create_session(State(state), Json(request))
            .await
            .expect("create session");

        let created = backend.created.lock().unwrap();
        assert_eq!(created[0].project_path, "/legacy/cwd");
        assert_eq!(created[0].cols, 88);
        assert_eq!(created[0].rows, 22);
        assert_eq!(created[0].initial_prompt.as_deref(), Some("run this"));
    }

    #[tokio::test]
    async fn create_session_preserves_backend_error_details() {
        let backend = Arc::new(MockTerminalBackend::default());
        *backend.create_error.lock().unwrap() = Some(AppError::coded_with_params(
            "PATH_NOT_FOUND",
            "Launch directory does not exist: /missing/repo",
            std::collections::HashMap::from([("path".to_string(), "/missing/repo".to_string())]),
        ));
        let state = test_state(backend);
        let request = CreateSessionRequest {
            core: PartialCreateSessionRequest {
                project_path: Some("/missing/repo".to_string()),
                ..Default::default()
            },
            cwd: None,
            force_new: false,
        };

        let error = match create_session(State(state), Json(request)).await {
            Ok(_) => panic!("backend launch error must be returned"),
            Err(error) => error,
        };

        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(error.1.contains("PATH_NOT_FOUND"));
        assert!(error.1.contains("/missing/repo"));
    }

    fn local() -> Option<Extension<RequestOrigin>> {
        Some(Extension(RequestOrigin::Local))
    }

    fn force_body() -> Bytes {
        Bytes::from_static(br#"{"force":true}"#)
    }

    #[tokio::test]
    async fn adopt_session_routes_force_body_to_force_adopt() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());

        let granted = adopt_session(
            State(state.clone()),
            Path("session-1".to_string()),
            local(),
            force_body(),
        )
        .await
        .expect("force adopt");
        assert!(granted.0);
        assert_eq!(
            backend.force_adopted.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
        assert!(backend.adopted.lock().unwrap().is_empty());

        // 缺省 body / `{}` / 纯空白仍走普通认领
        for (id, body) in [
            ("session-2", Bytes::new()),
            ("session-3", Bytes::from_static(b"{}")),
            ("session-4", Bytes::from_static(b" \n")),
        ] {
            let normal = adopt_session(State(state.clone()), Path(id.to_string()), None, body)
                .await
                .expect("normal adopt");
            assert!(normal.0);
        }
        assert_eq!(
            backend.adopted.lock().unwrap().as_slice(),
            &["session-2", "session-3", "session-4"].map(str::to_string)
        );
    }

    #[tokio::test]
    async fn adopt_session_rejects_malformed_body() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());
        let error = adopt_session(
            State(state),
            Path("session-1".to_string()),
            local(),
            Bytes::from_static(b"{not json"),
        )
        .await
        .expect_err("malformed body");
        assert_eq!(error.0, StatusCode::BAD_REQUEST);
        assert!(backend.adopted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn remote_force_adopt_is_denied_unless_enabled() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());

        // 远程来源 / 缺失来源标记：默认拒绝，且不触达后端。
        for origin in [Some(Extension(RequestOrigin::Remote)), None] {
            let error = adopt_session(
                State(state.clone()),
                Path("session-1".to_string()),
                origin,
                force_body(),
            )
            .await
            .expect_err("remote force must be denied by default");
            assert_eq!(error.0, StatusCode::FORBIDDEN);
            assert!(error.1.contains(FORCE_ADOPT_REMOTE_DENIED));
        }
        assert!(backend.force_adopted.lock().unwrap().is_empty());

        // 远程的普通认领不受影响。
        let normal = adopt_session(
            State(state.clone()),
            Path("session-2".to_string()),
            Some(Extension(RequestOrigin::Remote)),
            Bytes::new(),
        )
        .await
        .expect("remote normal adopt");
        assert!(normal.0);

        // 开启「允许远程强制抢占」后放行。
        let mut settings = state.settings_service.get_settings();
        assert!(!settings.web_access.allow_remote_force_adopt);
        settings.web_access.allow_remote_force_adopt = true;
        state
            .settings_service
            .update_settings(settings)
            .expect("enable remote force adopt");
        let granted = adopt_session(
            State(state),
            Path("session-3".to_string()),
            Some(Extension(RequestOrigin::Remote)),
            force_body(),
        )
        .await
        .expect("remote force allowed when enabled");
        assert!(granted.0);
        assert_eq!(
            backend.force_adopted.lock().unwrap().as_slice(),
            &["session-3".to_string()]
        );
    }

    #[tokio::test]
    async fn adopt_route_accepts_empty_body_without_content_type() {
        use axum::{body::Body, http::Request, routing::post, Router};
        use tower::ServiceExt;

        let backend = Arc::new(MockTerminalBackend::default());
        let app = Router::new()
            .route("/adopt/{id}", post(adopt_session))
            .with_state(test_state(backend.clone()));
        let response = app
            .oneshot(
                Request::post("/adopt/session-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            backend.adopted.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
    }

    #[test]
    fn force_claim_unsupported_maps_to_not_implemented() {
        let error =
            terminal_operation_error(AppError::coded(FORCE_CLAIM_UNSUPPORTED, "daemon too old"));
        assert_eq!(error.0, StatusCode::NOT_IMPLEMENTED);
        assert!(error.1.contains(FORCE_CLAIM_UNSUPPORTED));
    }

    #[tokio::test]
    async fn adopt_session_releases_claim_when_snapshot_fails() {
        let backend = Arc::new(MockTerminalBackend {
            claims_supported: true,
            adoption_snapshot_error: Mutex::new(Some(AppError::from("snapshot failed"))),
            ..Default::default()
        });
        let state = test_state(backend.clone());

        let error = adopt_session(
            State(state),
            Path("session-1".to_string()),
            None,
            Bytes::new(),
        )
        .await
        .expect_err("snapshot error must be returned");

        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(error.1.contains("snapshot failed"));
        assert_eq!(
            backend.releases.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
    }

    #[tokio::test]
    async fn adopt_session_releases_claim_when_observation_transfer_fails() {
        let backend = Arc::new(MockTerminalBackend {
            claims_supported: true,
            adoption_owner: Mutex::new(Some("owner-1".to_string())),
            ..Default::default()
        });
        let (state, database) = test_state_and_db(backend.clone());
        database
            .connection()
            .expect("database connection")
            .execute_batch("DROP TABLE terminal_sessions")
            .expect("drop terminal sessions table");

        let error = adopt_session(
            State(state),
            Path("session-1".to_string()),
            None,
            Bytes::new(),
        )
        .await
        .expect_err("observation transfer error must be returned");

        assert_eq!(error.0, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(error
            .1
            .contains("Failed to transfer terminal observation owner"));
        assert_eq!(
            backend.releases.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
    }

    #[tokio::test]
    async fn kill_route_only_forwards_paired_ui_reasons_and_respects_lease_conflicts() {
        use axum::{body::Body, http::Request, routing::delete, Router};
        use tower::ServiceExt;

        let backend = Arc::new(MockTerminalBackend::default());
        let app = Router::new()
            .route("/api/sessions/{id}", delete(kill_session))
            .with_state(test_state(backend.clone()));
        for (paired, query, expected) in [
            (true, "?reason=user-close", KillReason::UserClose),
            (true, "?reason=relaunch", KillReason::Relaunch),
            (true, "?reason=orphan-reclaim", KillReason::OrphanReclaim),
            (true, "?reason=mcp", KillReason::Unknown),
            (true, "?reason=daemon-reaper", KillReason::Unknown),
            (true, "?reason=launch-timeout", KillReason::Unknown),
            (true, "?reason=future", KillReason::Unknown),
            (true, "", KillReason::Unknown),
            (false, "?reason=relaunch", KillReason::Unknown),
        ] {
            let mut request = Request::delete(format!("/api/sessions/session-1{query}"));
            if paired {
                request = request.extension(DeviceTokenAuth("fixture".into()));
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            assert_eq!(backend.kill_reasons.lock().unwrap().pop(), Some(expected));
        }
        *backend.kill_error.lock().unwrap() = Some(AppError::coded("SESSION_CLAIMED", "busy"));
        let response = app
            .oneshot(
                Request::delete("/api/sessions/session-1?reason=relaunch")
                    .extension(DeviceTokenAuth("fixture".into()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            *backend.kill_reasons.lock().unwrap(),
            [KillReason::Relaunch]
        );
    }

    #[tokio::test]
    async fn terminal_operation_handlers_delegate_to_backend() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());

        assert_eq!(
            write_session(
                State(state.clone()),
                Path("session-1".to_string()),
                Json(WriteRequest {
                    data: "abc".to_string(),
                    // 缺省 = 用户输入，走普通 write 而非受回显判定的 write_reply。
                    source: None,
                }),
            )
            .await
            .expect("write"),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            submit_session(
                State(state.clone()),
                Path("session-1".to_string()),
                Json(SubmitRequest {
                    text: "hello".to_string(),
                }),
            )
            .await
            .expect("submit"),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            resize_session(
                State(state.clone()),
                Path("session-1".to_string()),
                Json(ResizeRequest {
                    cols: 120,
                    rows: 30
                }),
            )
            .await
            .expect("resize"),
            StatusCode::NO_CONTENT
        );
        let Json(status) = get_session_status(State(state.clone()), Path("session-1".to_string()))
            .await
            .expect("status");
        let Json(output) = get_session_output(
            State(state.clone()),
            Path("session-1".to_string()),
            Query(OutputQuery { lines: Some(10) }),
        )
        .await
        .expect("output");
        let Json(snapshot) =
            get_session_snapshot(State(state.clone()), Path("session-1".to_string()))
                .await
                .expect("snapshot");
        assert_eq!(
            kill_session(
                State(state),
                Path("session-1".to_string()),
                None,
                Query(KillQuery { reason: None })
            )
            .await
            .expect("kill"),
            StatusCode::NO_CONTENT
        );

        assert_eq!(status.status, SessionStatus::Idle);
        assert_eq!(output.lines, vec!["ready".to_string()]);
        assert!(snapshot.is_some());
        assert_eq!(
            backend.writes.lock().unwrap().as_slice(),
            &[("session-1".to_string(), "abc".to_string())]
        );
        assert_eq!(
            backend.submits.lock().unwrap().as_slice(),
            &[("session-1".to_string(), "hello".to_string())]
        );
        assert_eq!(
            backend.resizes.lock().unwrap().as_slice(),
            &[("session-1".to_string(), 120, 30)]
        );
        assert_eq!(
            backend.output_requests.lock().unwrap().as_slice(),
            &[("session-1".to_string(), 10)]
        );
        assert_eq!(
            backend.snapshot_requests.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
        assert_eq!(
            backend.kills.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
    }

    #[tokio::test]
    async fn create_session_rejects_combined_ssh_and_wsl_launch() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend);
        let request = CreateSessionRequest {
            core: PartialCreateSessionRequest {
                ssh: Some(SshConnectionInfo {
                    host: "example.com".to_string(),
                    port: 22,
                    user: Some("user".to_string()),
                    auth_method: None,
                    remote_path: "/repo".to_string(),
                    identity_file: None,
                    machine_id: None,
                }),
                wsl: Some(WslLaunchInfo {
                    remote_path: "/repo".to_string(),
                    workspace_remote_path: None,
                    distro: None,
                }),
                ..Default::default()
            },
            cwd: None,
            force_new: false,
        };

        let error = match create_session(State(state), Json(request)).await {
            Ok(_) => panic!("combined launch should fail"),
            Err(error) => error,
        };

        assert_eq!(error.0, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn late_cleanup_releases_reused_session_and_kills_fresh_session() {
        let reused_backend = MockTerminalBackend::default();
        cleanup_late_session(
            &reused_backend,
            CreateSessionOutcome {
                session_id: "reused".to_string(),
                reused_existing: true,
                resolved_model_id: None,
                resolved_account_id: None,
                resolved_provider_id: None,
            },
        )
        .expect("release reused session");
        assert_eq!(
            reused_backend.releases.lock().unwrap().as_slice(),
            &["reused"]
        );
        assert!(reused_backend.kills.lock().unwrap().is_empty());

        let fresh_backend = MockTerminalBackend::default();
        cleanup_late_session(
            &fresh_backend,
            CreateSessionOutcome {
                session_id: "fresh".to_string(),
                reused_existing: false,
                resolved_model_id: None,
                resolved_account_id: None,
                resolved_provider_id: None,
            },
        )
        .expect("kill fresh session");
        assert_eq!(fresh_backend.kills.lock().unwrap().as_slice(), &["fresh"]);
        assert!(fresh_backend.releases.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn recovery_snapshot_serializes_end_seq_and_string_epochs() {
        let backend = Arc::new(MockTerminalBackend::default());
        *backend.recovery.lock().unwrap() = Some(Some(TerminalRecoverySnapshot {
            checkpoint: Some(cc_panes_core::models::TerminalCheckpoint {
                checkpoint_epoch: 117232978312953918,
                anchor_seq: 10,
                snapshot_ansi: "photo".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 80,
                rows: 24,
                checkpointed_at_ms: 1,
            }),
            delta: "tail".to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            end_seq: 14,
            checkpoint_epoch: 117232978312953918,
            delta_geometry: None,
            delta_resizes: Vec::new(),
        }));
        let Json(dto) = get_session_recovery_snapshot(
            State(test_state(backend)),
            Path("session-1".to_string()),
            Query(RecoveryQuery::default()),
        )
        .await
        .expect("recovery");
        let wire = serde_json::to_value(dto).unwrap();
        assert_eq!(wire["endSeq"], 14);
        assert_eq!(wire["delta"], "tail");
        assert_eq!(wire["checkpointEpoch"], "117232978312953918");
        assert_eq!(wire["checkpoint"]["checkpointEpoch"], "117232978312953918");
        assert_eq!(wire["checkpoint"]["snapshotAnsi"], "photo");
    }

    #[tokio::test]
    async fn recovery_snapshot_missing_session_is_structured_not_found() {
        let backend = Arc::new(MockTerminalBackend::default());
        *backend.recovery.lock().unwrap() = Some(None);
        let (status, Json(body)) = get_session_recovery_snapshot(
            State(test_state(backend)),
            Path("gone".to_string()),
            Query(RecoveryQuery::default()),
        )
        .await
        .expect_err("missing session");
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["code"], "NOT_FOUND");
    }

    #[tokio::test]
    async fn recovery_snapshot_falls_back_to_legacy_replay_without_seq() {
        let backend = Arc::new(MockTerminalBackend::default());
        let Json(dto) = get_session_recovery_snapshot(
            State(test_state(backend.clone())),
            Path("session-1".to_string()),
            Query(RecoveryQuery::default()),
        )
        .await
        .expect("legacy fallback");
        let wire = serde_json::to_value(dto).unwrap();
        assert!(wire["checkpoint"].is_null());
        assert_eq!(wire["delta"], "\u{1b}[2J");
        assert_eq!(wire["endSeq"], 0);
        assert_eq!(wire["checkpointEpoch"], "0");
        assert_eq!(
            backend.snapshot_requests.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
    }

    fn recovery_with(delta: &str, resizes: Vec<(u64, u16, u16)>) -> TerminalRecoverySnapshot {
        TerminalRecoverySnapshot {
            checkpoint: Some(cc_panes_core::models::TerminalCheckpoint {
                checkpoint_epoch: 1,
                anchor_seq: 0,
                snapshot_ansi: "photo".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 100,
                rows: 30,
                checkpointed_at_ms: 1,
            }),
            delta: delta.to_string(),
            buffer_mode: TerminalBufferMode::Normal,
            end_seq: 999,
            checkpoint_epoch: 1,
            delta_geometry: Some(TerminalGeometry {
                cols: 120,
                rows: 40,
            }),
            delta_resizes: resizes
                .into_iter()
                .map(
                    |(offset, cols, rows)| cc_panes_core::models::TerminalDeltaResize {
                        offset,
                        cols,
                        rows,
                    },
                )
                .collect(),
        }
    }

    #[test]
    fn trim_keeps_short_delta_untouched() {
        let mut snap = recovery_with("line1\nline2\n", vec![]);
        trim_recovery_delta(&mut snap, 100);
        assert_eq!(snap.delta, "line1\nline2\n");
        assert!(snap.checkpoint.is_some());
    }

    #[test]
    fn trim_cuts_at_line_boundary_drops_photo_and_shifts_resizes() {
        // "aaaa\n" 5 + "bbbb\n" 5 + "cc😀\n" 5 (emoji = 2 UTF-16) + "dddd\n" 5 = 20 units
        let delta = "aaaa\nbbbb\ncc😀\ndddd\n";
        let mut snap = recovery_with(delta, vec![(3, 90, 20), (12, 80, 24), (17, 70, 22)]);
        trim_recovery_delta(&mut snap, 12);
        // 需要丢 8 个码元 → 落在第二行中间，从第二行之后（第 10 个码元）开始
        assert_eq!(snap.delta, format!("{TRIM_PREFIX}cc😀\ndddd\n"));
        assert!(snap.checkpoint.is_none());
        assert_eq!(snap.end_seq, 999);
        // offset 3 在截断点之前 → 成为起点网格；12、17 平移 10 再加前缀长度
        assert_eq!(
            snap.delta_geometry,
            Some(TerminalGeometry { cols: 90, rows: 20 })
        );
        let prefix = TRIM_PREFIX.encode_utf16().count() as u64;
        let offsets: Vec<u64> = snap.delta_resizes.iter().map(|r| r.offset).collect();
        assert_eq!(offsets, vec![2 + prefix, 7 + prefix]);
        let tail: Vec<u16> = snap.delta.encode_utf16().collect();
        assert_eq!(
            String::from_utf16(&tail[(2 + prefix) as usize..]).unwrap(),
            "😀\ndddd\n"
        );
    }

    #[tokio::test]
    async fn recovery_snapshot_honors_max_delta_query() {
        let backend = Arc::new(MockTerminalBackend::default());
        let long = "0123456789\n".repeat(1000);
        *backend.recovery.lock().unwrap() = Some(Some(recovery_with(&long, vec![])));
        let Json(dto) = get_session_recovery_snapshot(
            State(test_state(backend)),
            Path("session-1".to_string()),
            Query(RecoveryQuery {
                max_delta: Some(110),
                ..Default::default()
            }),
        )
        .await
        .expect("recovery");
        let wire = serde_json::to_value(dto).unwrap();
        let delta = wire["delta"].as_str().unwrap();
        assert!(delta.len() <= 110 + TRIM_PREFIX.len());
        assert!(wire["checkpoint"].is_null());
        assert_eq!(wire["endSeq"], 999);
    }

    #[test]
    fn since_returns_only_the_increment_in_the_same_epoch() {
        // delta = 「ab😀\ncd\n」，UTF-8 共 10 字节，end_seq=999 → 起点 989
        let mut snap = recovery_with("ab😀\ncd\n", vec![(3, 90, 20), (6, 80, 24)]);
        let start = 999 - "ab😀\ncd\n".len() as u64;
        // since 落在 😀 之后（a b + 4 字节 emoji = 6 字节）
        assert!(apply_since(&mut snap, start + 6, 1, None));
        assert_eq!(snap.delta, "\ncd\n");
        assert!(snap.checkpoint.is_none());
        // 截断点 = 「ab😀」= 4 个 UTF-16 码元：offset 3 生效为起点网格，6 平移成 2
        assert_eq!(
            snap.delta_geometry,
            Some(TerminalGeometry { cols: 90, rows: 20 })
        );
        assert_eq!(
            snap.delta_resizes
                .iter()
                .map(|r| r.offset)
                .collect::<Vec<_>>(),
            vec![2]
        );
    }

    #[test]
    fn since_rejects_other_epoch_out_of_window_mid_char_and_too_large() {
        let base = recovery_with("ab😀\ncd\n", vec![]);
        let start = 999 - base.delta.len() as u64;
        for (since, epoch, max) in [
            (start + 6, 2, None), // epoch 变了（会话重启 / 换 daemon）
            (start - 1, 1, None), // 已滑出保留窗口
            (1000, 1, None),      // 超过末尾
            (start + 3, 1, None), // 落在 emoji 中间
            (start, 1, Some(3)),  // 增量比 maxDelta 还大
        ] {
            let mut snap = base.clone();
            assert!(
                !apply_since(&mut snap, since, epoch, max),
                "since={since} epoch={epoch}"
            );
            assert_eq!(snap.delta, base.delta);
        }
    }

    #[tokio::test]
    async fn recovery_snapshot_echoes_applied_since() {
        let backend = Arc::new(MockTerminalBackend::default());
        *backend.recovery.lock().unwrap() = Some(Some(recovery_with("hello\nworld\n", vec![])));
        let start = 999 - "hello\nworld\n".len() as u64;
        let Json(dto) = get_session_recovery_snapshot(
            State(test_state(backend)),
            Path("session-1".to_string()),
            Query(RecoveryQuery {
                max_delta: Some(1000),
                since_seq: Some(start + 6),
                epoch: Some("1".to_string()),
            }),
        )
        .await
        .expect("recovery");
        let wire = serde_json::to_value(dto).unwrap();
        assert_eq!(wire["delta"], "world\n");
        assert_eq!(wire["sinceSeq"], start + 6);
        assert_eq!(wire["endSeq"], 999);
    }

    fn seed_launch(state: &AppState, launch_id: &str) {
        state
            .launch_history_service
            .add(
                launch_id, "Project", "/repo", "claude", "local", None, None, None, None, None,
                None, None, None, None, None,
            )
            .expect("seed launch history");
    }

    fn resume_request(launch_id: &str, force_new: bool) -> CreateSessionRequest {
        CreateSessionRequest {
            core: PartialCreateSessionRequest {
                launch_id: Some(launch_id.to_string()),
                project_path: Some("/repo".to_string()),
                cli_tool: CliTool::Claude,
                resume_id: Some("conv-1".to_string()),
                ..Default::default()
            },
            cwd: None,
            force_new,
        }
    }

    #[tokio::test]
    async fn resume_reuses_tabless_live_pty_of_same_conversation() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());
        // 手机早先续接的那份：PTY session-1 还活着（mock 的 get_all_status 报它 idle），没有任何桌面标签
        seed_launch(&state, "ios-first");
        state
            .launch_history_service
            .bind_pty_session("ios-first", "session-1", "claude", None, None, None)
            .expect("bind");
        state
            .launch_history_service
            .update_resume_session_with_source_by_pty("session-1", "conv-1", "hook")
            .expect("resume id");
        // 手机这次照例先登记一条启动记录再建会话
        seed_launch(&state, "ios-second");

        let (status, Json(response)) = create_session(
            State(state.clone()),
            Json(resume_request("ios-second", false)),
        )
        .await
        .expect("create session");

        assert_eq!(status, StatusCode::OK);
        assert_eq!(response.session_id, "session-1");
        assert!(response.reused_existing);
        assert!(backend.created.lock().unwrap().is_empty());
        // 预登记、没绑上 PTY 的那条不留在启动历史里
        assert!(state
            .launch_history_service
            .find_by_launch_id("ios-second")
            .expect("query")
            .is_none());
        let wire = serde_json::to_value(&response).expect("json");
        assert_eq!(wire["reusedExisting"], true);
    }

    #[tokio::test]
    async fn resume_force_new_still_spawns() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend.clone());
        seed_launch(&state, "first");
        state
            .launch_history_service
            .bind_pty_session("first", "session-1", "claude", None, None, None)
            .expect("bind");
        state
            .launch_history_service
            .update_resume_session_with_source_by_pty("session-1", "conv-1", "hook")
            .expect("resume id");
        seed_launch(&state, "second");

        let (status, Json(response)) =
            create_session(State(state), Json(resume_request("second", true)))
                .await
                .expect("create session");

        assert_eq!(status, StatusCode::CREATED);
        assert!(!response.reused_existing);
        assert_eq!(backend.created.lock().unwrap().len(), 1);
        assert!(serde_json::to_value(&response)
            .expect("json")
            .get("reusedExisting")
            .is_none());
    }

    #[tokio::test]
    async fn back_to_back_resumes_of_one_conversation_spawn_once() {
        let backend = Arc::new(MockTerminalBackend::default());
        // 新建出来的就是 mock 状态列表里那个活会话
        *backend.created_session_id.lock().unwrap() = Some("session-1".to_string());
        let state = test_state(backend.clone());
        seed_launch(&state, "tap-1");
        seed_launch(&state, "tap-2");

        let first = create_session(State(state.clone()), Json(resume_request("tap-1", false)));
        let second = create_session(State(state.clone()), Json(resume_request("tap-2", false)));
        let (a, b) = tokio::join!(first, second);
        let (a, b) = (a.expect("first").1 .0, b.expect("second").1 .0);

        assert_eq!(backend.created.lock().unwrap().len(), 1);
        assert_eq!(a.session_id, "session-1");
        assert_eq!(b.session_id, "session-1");
        assert!(a.reused_existing ^ b.reused_existing);
        // 下发的 resume id 立刻记在启动记录上（不等 CLI hook）
        let record = state
            .launch_history_service
            .find_by_pty_session_id("session-1")
            .expect("query")
            .expect("row");
        assert_eq!(record.resume_session_id.as_deref(), Some("conv-1"));
    }

    #[tokio::test]
    async fn live_by_resume_reports_tabless_pty() {
        let backend = Arc::new(MockTerminalBackend::default());
        let state = test_state(backend);
        seed_launch(&state, "ios-first");
        state
            .launch_history_service
            .bind_pty_session("ios-first", "session-1", "claude", None, None, None)
            .expect("bind");
        state
            .launch_history_service
            .update_resume_session_with_source_by_pty("session-1", "conv-1", "hook")
            .expect("resume id");

        let query = |cli: &str, resume: &str| LiveByResumeQuery {
            cli_tool: cli.to_string(),
            resume_id: resume.to_string(),
        };
        let Json(found) =
            live_session_by_resume(State(state.clone()), Query(query("claude", "conv-1")))
                .await
                .expect("lookup");
        assert_eq!(found.session_id.as_deref(), Some("session-1"));
        let Json(other_cli) =
            live_session_by_resume(State(state.clone()), Query(query("codex", "conv-1")))
                .await
                .expect("lookup");
        assert_eq!(other_cli.session_id, None);
        let Json(unknown) = live_session_by_resume(State(state), Query(query("claude", "nope")))
            .await
            .expect("lookup");
        assert_eq!(unknown.session_id, None);
    }

    /// docs/123 S2b（Codex S2 第二轮 #1、#2）：data.db 只读时，建会话和接管会话在碰后端
    /// 之前就被写路由策略拒掉——不会先 spawn PTY / 拿 claim 再因为写不进库而回滚。
    #[tokio::test]
    async fn read_only_db_rejects_create_and_adopt_before_touching_the_backend() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        async fn post(
            router: &axum::Router,
            uri: &str,
            body: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let response = router
                .clone()
                .oneshot(
                    Request::post(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, serde_json::from_slice(&bytes).unwrap_or_default())
        }

        let older = crate::db_open::fixtures::DesktopDb::older("terminal-read-only");
        let backend = Arc::new(MockTerminalBackend {
            claims_supported: true,
            ..Default::default()
        });
        *backend.adoption_owner.lock().unwrap() = Some("owner".to_string());
        let mut state = test_state(backend.clone());
        state.db_access = crate::db_open::open_web_database(
            &older.path,
            crate::db_open::EffectiveDbMode::Follower,
            cc_panes_core::repository::HostPlatform::default(),
        )
        .expect("open companion")
        .access;
        let router = crate::routes::build_router(state);

        let (status, body) = post(
            &router,
            "/api/sessions",
            json!({"projectPath": "/default/project", "cliTool": "none"}),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["code"], crate::route_policy::DB_READ_ONLY_CODE);
        assert!(backend.created.lock().unwrap().is_empty(), "no PTY spawned");

        for force in [false, true] {
            let (status, body) = post(
                &router,
                "/api/sessions/session-1/adopt",
                json!({"force": force}),
            )
            .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_eq!(body["code"], crate::route_policy::DB_READ_ONLY_CODE);
        }
        assert!(backend.adopted.lock().unwrap().is_empty(), "no claim taken");
        assert!(
            backend.force_adopted.lock().unwrap().is_empty(),
            "no owner displaced"
        );
        assert!(backend.releases.lock().unwrap().is_empty());

        // 对照：库可写时同一个路由器配置确实能走到后端。
        let current = crate::db_open::fixtures::DesktopDb::new("terminal-writable");
        let mut state = test_state(backend.clone());
        state.db_access = crate::db_open::open_web_database(
            &current.path,
            crate::db_open::EffectiveDbMode::Follower,
            cc_panes_core::repository::HostPlatform::default(),
        )
        .expect("open companion")
        .access;
        let router = crate::routes::build_router(state);
        let (status, body) = post(
            &router,
            "/api/sessions/session-1/adopt",
            json!({"force": false}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(backend.adopted.lock().unwrap().as_slice(), ["session-1"]);
    }
}
