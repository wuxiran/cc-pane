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
        pending_approval::paste_into_session,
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
    } else if message.contains("TERMINAL_AWAITING_ANSWER")
        || message.contains("TERMINAL_INPUT_NOT_READY")
    {
        StatusCode::CONFLICT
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
#[path = "terminal_path_link_tests.rs"]
mod terminal_path_link_tests;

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
    /// 调用方附加的 HTTP MCP（只作用于这一次启动；校验在 core 创建会话时做）。
    #[serde(default)]
    pub extra_mcp_servers: Vec<cc_panes_core::models::ExtraMcpServer>,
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
    /// `"system"` = 前端代答的终端查询回复（CPR / DA / OSC 颜色）；`"paste"` = 放进输入框、
    /// 不回车。缺省视为用户输入。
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
        extra_mcp_servers: req.core.extra_mcp_servers,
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

    // 手机续接时没带运行配置：沿用这个对话原来那份，否则会用默认启动程序去找别的账号里的对话。
    let mut core_request = core_request;
    inherit_resume_profile(&state, &mut core_request);
    let mut observation_request = core_request.clone();
    // 常驻 daemon 的运行配置可能过期（旧二进制不热重载）：YOLO 未显式指定时，用本进程最新的
    // 运行配置算出实际生效值再下发。只影响这次启动，落库的请求保持「跟随运行配置」。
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
    let issued_resume_id = outcome.issued_resume_id;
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

    // 新开和续接：对话 id 都是我们自己下发的，立刻记到这条启动记录上（来源 issued，CLI hook 之后
    // 报上来的会按优先级覆盖）。否则在 hook 上报前的几秒里，同一对话的下一个续接请求查不到它；
    // 桌面没开时 hook 没人接，会一直查不到。
    if let Some(resume_id) = resume_guard
        .as_ref()
        .and(observation_request.resume_id.as_deref())
        .or(issued_resume_id.as_deref().filter(|_| !reused_existing))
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

/// 续接请求没点名运行配置和供应商时，补上这个对话上次用的那份（已删掉的配置不补）。
fn inherit_resume_profile(state: &AppState, request: &mut CoreCreateSessionRequest) {
    let Some(resume_id) = request.resume_id.as_deref().map(str::trim) else {
        return;
    };
    if resume_id.is_empty() || request.launch_profile_id.is_some() || request.provider_id.is_some()
    {
        return;
    }
    let cli_tool = request.effective_cli_tool();
    match state
        .launch_history_service
        .launch_profile_for_resume(cli_tool.as_id(), resume_id)
        .map(|found| {
            found.or_else(|| profile_of_transcript_root(state, cli_tool.as_id(), resume_id))
        }) {
        Ok(Some(profile)) if state.launch_profile_service.get_profile(&profile).is_some() => {
            request.launch_profile_id = Some(profile);
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(resume_id, %error, "failed to look up the profile of a resumed conversation");
        }
    }
}

/// 启动记录里没有这个对话的配置时按转录所在的数据目录推断：每个客户端各有自己的目录，
/// 用同一目录里最近一次启动的那份（已删掉的配置跳过）。
fn profile_of_transcript_root(state: &AppState, cli_tool: &str, resume_id: &str) -> Option<String> {
    let index = &state.session_index_service;
    let own = index.lookup_sessions(&[resume_id.to_string()]).ok()?;
    let root = transcript_root(&own.first()?.file_path)?;
    let records = state.launch_history_service.list(500).ok()?;
    let candidates: Vec<(String, String)> = records
        .into_iter()
        .filter(|record| record.cli_tool == cli_tool)
        .filter_map(|record| Some((record.resume_session_id?, record.launch_profile_id?)))
        .filter(|(_, profile)| state.launch_profile_service.get_profile(profile).is_some())
        .collect();
    // 查索引一次有条数上限，分批查；记录按启动时间从新到旧，先对上的就是最近的
    candidates.chunks(50).find_map(|batch| {
        let ids: Vec<String> = batch.iter().map(|(resume, _)| resume.clone()).collect();
        let same_root: std::collections::HashSet<String> = index
            .lookup_sessions(&ids)
            .ok()?
            .into_iter()
            .filter(|entry| transcript_root(&entry.file_path).as_ref() == Some(&root))
            .map(|entry| entry.session_id)
            .collect();
        batch
            .iter()
            .find(|(resume, _)| same_root.contains(resume))
            .map(|(_, profile)| profile.clone())
    })
}

/// 转录路径里 `/projects/` 之前的那段 = 客户端的数据目录。
fn transcript_root(file_path: &str) -> Option<String> {
    let path = file_path.replace('\\', "/");
    path.find("/projects/")
        .filter(|at| *at > 0)
        .map(|at| path[..at].to_string())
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

/// `GET /api/sessions` 的一行：会话状态 + 用户最后说的一句话（手机列表的副标题；没有就省略）。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListItem {
    #[serde(flatten)]
    pub status: SessionStatusInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<String>,
}

/// 问终端后端（daemon 模式下是一次同步的 HTTP 往返）：放到阻塞线程上，
/// daemon 慢的时候不占住本来就只有几条的 I/O 线程，拖慢别的请求。
async fn with_backend<T: Send + 'static>(
    state: &AppState,
    call: impl FnOnce(&dyn TerminalBackend) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let backend = state.terminal_backend.clone();
    tokio::task::spawn_blocking(move || call(backend.as_ref()))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

/// GET /api/sessions — list all active sessions
pub async fn list_sessions(
    State(state): State<AppState>,
) -> Result<Json<Vec<SessionListItem>>, (StatusCode, String)> {
    let statuses = with_backend(&state, |backend| backend.get_all_status())
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to get sessions");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to list sessions".to_string(),
            )
        })?;

    let ids: Vec<String> = statuses.iter().map(|s| s.session_id.clone()).collect();
    let mut prompts = session_last_prompts(&state, ids).await;
    Ok(Json(
        statuses
            .into_iter()
            .map(|status| SessionListItem {
                last_prompt: prompts.remove(&status.session_id),
                status,
            })
            .collect(),
    ))
}

/// 读不到只是少一行副标题，不影响会话列表。
async fn session_last_prompts(state: &AppState, ids: Vec<String>) -> HashMap<String, String> {
    let history = state.launch_history_service.clone();
    match tokio::task::spawn_blocking(move || history.last_prompts_by_pty_session_ids(&ids)).await {
        Ok(Ok(prompts)) => prompts,
        Ok(Err(error)) => {
            tracing::warn!(%error, "Failed to read last prompts of sessions");
            HashMap::new()
        }
        Err(error) => {
            tracing::warn!(%error, "Reading last prompts of sessions panicked");
            HashMap::new()
        }
    }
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
    let status = with_backend(&state, move |backend| backend.get_session_status(&id))
        .await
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
    let write = match req.source.as_deref() {
        Some("system") => state.terminal_backend.write_reply(&id, &req.data),
        Some("paste") => paste_into_session(state.terminal_backend.as_ref(), &id, &req.data),
        _ => state.terminal_backend.write(&id, &req.data),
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
    let session_id = id.clone();
    let output = with_backend(&state, move |backend| {
        backend.get_session_output(&session_id, lines)
    })
    .await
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
#[path = "terminal_tests.rs"]
mod tests;
