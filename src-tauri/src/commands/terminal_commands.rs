use crate::models::TerminalReplaySnapshot;
use crate::models::{CreateSessionRequest, ResizeRequest};
use crate::services::terminal_service;
use crate::services::terminal_service::{KillReason, SessionOutput};
use crate::services::{
    BridgeStats, CreatedLaunchHistory, HistoryWatchManager, LaunchHistoryService,
    SessionRestoreService, SessionStatusInfo, SettingsService, ShellInfo, TerminalAdoptionSnapshot,
    TerminalBackendKind, TerminalBackendState, TerminalDaemonEventBridge, TerminalService,
};
use crate::utils::error::AppError;
use crate::utils::{validate_launch_cwd, validate_ssh_info, AppResult, LaunchRuntime};
use cc_cli_adapters::{CliToolInfo, CliToolRegistry};
use cc_panes_core::models::{CheckpointDto, RecoverySnapshotDto};
// 出生凭证落库 / 失败清理已提到 cc-panes-core，由 Tauri 命令、REST、orchestrator
// launch_task 三条创建路径共用，保证行为（含 fail-closed 语义）一致。
use cc_panes_core::services::session_provenance_persist::{
    cleanup_failed_session_persistence, persist_created_session_observation,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tracing::{debug, warn};

/// Keep daemon TCP, PTY and history I/O off the command dispatch thread.
async fn run_terminal_blocking<T: Send + 'static>(
    operation: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(operation)
        .await
        .map_err(|error| AppError::from(format!("Terminal operation failed: {error}")))?
}

const TAURI_CREATE_DEADLINE: Duration = Duration::from_secs(50);

fn launch_project_name(project_path: &str) -> String {
    let trimmed = project_path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn launch_timeout_error(launch_id: Option<&str>, request: &CreateSessionRequest) -> AppError {
    let runtime = if request.ssh.is_some() {
        "ssh"
    } else if request.wsl.is_some() {
        "wsl"
    } else {
        "local"
    };
    let mut params = HashMap::from([
        ("runtime".to_string(), runtime.to_string()),
        ("stage".to_string(), "backend.create_session".to_string()),
        (
            "timeoutMs".to_string(),
            TAURI_CREATE_DEADLINE.as_millis().to_string(),
        ),
    ]);
    if let Some(launch_id) = launch_id {
        params.insert("launchId".to_string(), launch_id.to_string());
    }
    AppError::coded_with_params(
        "LAUNCH_TIMEOUT",
        format!(
            "Terminal launch exceeded {}ms",
            TAURI_CREATE_DEADLINE.as_millis()
        ),
        params,
    )
}

/// WSL 启动安全网：orchestrator 绑定回环且 WSL 非 mirrored 网络时，
/// WSL 内 CLI 可能无法回连 MCP —— warn + 广播 terminal-launch-warning 供前端 toast 提示。
/// mirrored 网络下 WSL 内 127.0.0.1 直达宿主，回环绑定无影响，不提示。
fn warn_if_orchestrator_unreachable_from_wsl(app_handle: &AppHandle) {
    let Some(orchestrator) = app_handle.try_state::<Arc<crate::services::OrchestratorService>>()
    else {
        return;
    };
    let Some(bind) = orchestrator.bind_decision() else {
        return;
    };
    if bind.host != "127.0.0.1" || bind.wsl_mirrored == Some(true) {
        return;
    }
    warn!(
        "[orchestrator] WSL session launched while orchestrator is loopback-bound \
         (mode={}) and WSL networking is not mirrored; ccpanes MCP may be unreachable from WSL",
        bind.mode
    );
    let _ = app_handle.emit(
        "terminal-launch-warning",
        serde_json::json!({
            "kind": "orchestratorLoopbackWsl",
            "bindMode": bind.mode,
        }),
    );
}

fn is_idempotent_kill_error(error: &AppError) -> bool {
    // fix(H2) review: typed NotFound replaces fragile string-only not-found detection.
    matches!(error, AppError::NotFound(_))
        || error
            .to_string()
            .to_ascii_lowercase()
            .contains("already exited")
}

fn summarize_terminal_input(data: &str) -> serde_json::Value {
    serde_json::json!({ "charCount": data.chars().count(), "utf8Bytes": data.len() })
}

/// 创建终端会话
#[tauri::command]
pub async fn create_terminal_session(
    app_handle: AppHandle,
    service: State<'_, Arc<TerminalBackendState>>,
    launch_history_service: State<'_, Arc<LaunchHistoryService>>,
    history_watch_manager: State<'_, Arc<HistoryWatchManager>>,
    session_restore_service: State<'_, Arc<SessionRestoreService>>,
    request: Option<CreateSessionRequest>,
) -> AppResult<String> {
    let request = request
        .ok_or_else(|| AppError::from("create_terminal_session requires a non-null request"))?;

    debug!(
        project_path = %request.project_path,
        ssh = request.ssh.is_some(),
        wsl = request.wsl.is_some(),
        "cmd::create_terminal_session"
    );

    if request.ssh.is_some() && request.wsl.is_some() {
        return Err(AppError::from(
            "SSH and WSL launch options cannot be combined",
        ));
    }

    if let Some(ref ssh_info) = request.ssh {
        validate_ssh_info(ssh_info)?;
    } else {
        let runtime = if request.wsl.is_some() {
            LaunchRuntime::Wsl
        } else {
            LaunchRuntime::Local
        };
        validate_launch_cwd(
            &request.project_path,
            request.workspace_path.as_deref(),
            runtime,
        )?;
    }

    // 安全网：orchestrator 只绑了回环时，WSL 内 CLI 无法回连宿主 MCP 端点。
    // 不阻断启动（终端本身可用），仅告警 + 通知前端提示用户调整绑定模式后重启。
    if request.wsl.is_some() {
        warn_if_orchestrator_unreachable_from_wsl(&app_handle);
    }

    let project_path = request.project_path.clone();
    let launch_binding = request.launch_id.clone();
    let mut observation_request = request.clone();
    let launch_id_for_timeout = request.launch_id.clone();
    let observation_request_for_timeout = request.clone();
    let recovery_handle = app_handle.clone();
    let recovery_state = (*service).clone();
    let mut create_task = tauri::async_runtime::spawn_blocking(move || {
        recovery_state.create_session_with_recovery(&recovery_handle, request)
    });
    let result = match tokio::time::timeout(TAURI_CREATE_DEADLINE, &mut create_task).await {
        Ok(result) => result.map_err(|e| AppError::from(e.to_string()))?,
        Err(_) => {
            let cancel_backend = service.backend();
            if let Some(launch_id) = launch_id_for_timeout.clone() {
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = cancel_backend.cancel_launch(&launch_id);
                });
            }
            tauri::async_runtime::spawn(async move {
                if let Ok(Ok(created)) = create_task.await {
                    let reused_existing = created.reused_existing;
                    let backend = created.backend;
                    let session_id = created.session_id;
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        cleanup_failed_session_persistence(
                            backend.as_ref(),
                            &session_id,
                            reused_existing,
                        )
                    })
                    .await;
                }
            });
            return Err(launch_timeout_error(
                launch_id_for_timeout.as_deref(),
                &observation_request_for_timeout,
            ));
        }
    };
    let created = result?;
    let session_id = created.session_id;
    let backend = created.backend;
    let reused_existing = created.reused_existing;
    let resolved_model_id = created.resolved_model_id;
    // 落库（会话恢复 + 启动历史）一律记「实际用的账号」；后端没报（旧 daemon）才退回请求里点名的。
    let resolved_account_id = created
        .resolved_account_id
        .or_else(|| observation_request.provider_account_id.clone());
    observation_request.provider_account_id = resolved_account_id.clone();
    // 供应商同理记「实际用的那一家」：请求没点名时它是继承来的（运行配置 / 工作空间 / 默认值），
    // 之后可能换掉，而账号 id 只在原来那家有意义。原生启动（没解析出供应商）保持请求原值。
    observation_request.provider_id = created
        .resolved_provider_id
        .or_else(|| observation_request.provider_id.clone());

    // A claim-capable daemon must issue immutable birth evidence, and it must reach SQLite before
    // the session id is returned to the webview. Otherwise a crash in this window recreates the
    // original ambiguity: a live PTY with no trustworthy cross-instance join key.
    if backend.claims_supported() {
        let persist_backend = backend.clone();
        let persist_service = (*session_restore_service).clone();
        let persist_session_id = session_id.clone();
        let persistence_request = observation_request.clone();
        let persist_result = tauri::async_runtime::spawn_blocking(move || {
            persist_created_session_observation(
                persist_backend.as_ref(),
                persist_service.as_ref(),
                &persistence_request,
                &persist_session_id,
                reused_existing,
            )
        })
        .await
        .map_err(|error| AppError::from(error.to_string()))
        .and_then(|result| result);
        if let Err(error) = persist_result {
            let cleanup_backend = backend.clone();
            let cleanup_session_id = session_id.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                cleanup_failed_session_persistence(
                    cleanup_backend.as_ref(),
                    &cleanup_session_id,
                    reused_existing,
                )
            })
            .await;
            return Err(error);
        }
    }

    if let Some(launch_id) = launch_binding {
        let effective_cli_tool = observation_request.effective_cli_tool();
        let cli_tool = effective_cli_tool.as_id();
        let mut bound = false;
        for attempt in 0..10 {
            match launch_history_service.bind_pty_session(
                &launch_id,
                &session_id,
                cli_tool,
                resolved_model_id.as_deref(),
                observation_request.provider_id.as_deref(),
                resolved_account_id.as_deref(),
            ) {
                Ok(Some(_)) => {
                    bound = true;
                    break;
                }
                Ok(None) if attempt < 9 => {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                Ok(None) => {}
                Err(error) => {
                    warn!(launch_id = %launch_id, session_id = %session_id, cli_tool, error = %error, "failed to bind PTY to launch history");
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
            let launch_cwd = if let Some(cwd) = observation_request.launch_cwd.as_deref() {
                Some(cwd)
            } else if observation_request.ssh.is_some() {
                Some(observation_request.project_path.as_str())
            } else {
                observation_request
                    .workspace_path
                    .as_deref()
                    .or(Some(observation_request.project_path.as_str()))
            };
            match launch_history_service.bind_or_add_created_session(CreatedLaunchHistory {
                launch_id: &launch_id,
                project_name: &project_name,
                project_path: &observation_request.project_path,
                pty_session_id: &session_id,
                cli_tool,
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
            }) {
                Ok(_) => {}
                Err(error) => warn!(
                    launch_id = %launch_id,
                    session_id = %session_id,
                    cli_tool,
                    error = %error,
                    "failed to create fallback launch history row"
                ),
            }
        }
    }

    if let Err(error) = history_watch_manager.on_session_created(&session_id, &project_path) {
        warn!(session_id = %session_id, error = %error, "failed to start local history watcher");
    }

    let status_backend = backend.clone();
    let status_session_id = session_id.clone();
    match tauri::async_runtime::spawn_blocking(move || {
        status_backend.get_session_status(&status_session_id)
    })
    .await
    {
        Ok(Ok(status))
            if status
                .as_ref()
                .is_none_or(|value| value.status.is_terminal()) =>
        {
            history_watch_manager.on_session_ended(&session_id);
        }
        Ok(Err(error)) => {
            warn!(session_id = %session_id, error = %error, "failed to verify terminal status after creation");
        }
        Err(error) => {
            warn!(session_id = %session_id, error = %error, "terminal status verification task failed");
        }
        _ => {}
    }

    if service.kind() == TerminalBackendKind::Daemon || service.is_remote_session(&session_id) {
        let bridge = app_handle.state::<Arc<TerminalDaemonEventBridge>>();
        bridge.start_session(session_id.clone(), backend);
    }

    Ok(session_id)
}

/// 获取 daemon 事件 bridge 的连接模式与重试统计。
#[tauri::command]
pub fn get_bridge_stats(
    bridge: State<'_, Arc<TerminalDaemonEventBridge>>,
) -> AppResult<BridgeStats> {
    Ok(bridge.stats())
}

/// 向终端写入数据
#[tauri::command]
pub async fn write_terminal(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    data: String,
    // `"system"` = 前端代答的终端查询回复；缺省视为用户输入。
    source: Option<String>,
) -> AppResult<()> {
    debug!(
        session_id = %session_id,
        input = %summarize_terminal_input(&data),
        "terminal-input.trace tauri.write_terminal"
    );
    let backend = service.backend();
    // PTY/daemon writes can wait on another thread or socket. Keep that wait
    // off the native UI thread, which also handles WebView2 IME messages.
    // The frontend input queue and backend per-session lock retain ordering.
    tauri::async_runtime::spawn_blocking(move || {
        if source.as_deref() == Some("system") {
            backend.write_reply(&session_id, &data)
        } else {
            backend.write(&session_id, &data)
        }
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
}

/// 调整终端大小
#[tauri::command]
pub async fn resize_terminal(
    service: State<'_, Arc<TerminalBackendState>>,
    request: ResizeRequest,
) -> AppResult<()> {
    let service = Arc::clone(service.inner());
    run_terminal_blocking(move || {
        debug!(session_id = %request.session_id, "cmd::resize_terminal");
        service
            .backend()
            .resize(&request.session_id, request.cols, request.rows)
    })
    .await
}

/// 前端未标注来源时默认 user-close：kill_terminal 的既有调用方
/// （关标签/关面板/快捷键）全部是用户操作。
fn resolve_kill_reason(reason: Option<String>) -> KillReason {
    match reason {
        Some(value) => KillReason::parse(Some(value.as_str())),
        None => KillReason::UserClose,
    }
}

/// 关闭终端会话（async + spawn_blocking 防止阻塞主线程）
#[tauri::command]
pub async fn kill_terminal(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    reason: Option<String>,
) -> AppResult<()> {
    debug!(session_id = %session_id, "cmd::kill_terminal");
    let backend = service.backend();
    let kill_reason = resolve_kill_reason(reason);
    let result = tauri::async_runtime::spawn_blocking(move || {
        backend.kill_with_reason(&session_id, kill_reason)
    })
    .await
    .map_err(|e| AppError::from(e.to_string()))?;
    result
}

/// 幂等关闭终端会话：不存在或已退出都视为成功。
#[tauri::command]
pub async fn kill_terminal_idempotent(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    reason: Option<String>,
) -> AppResult<()> {
    debug!(session_id = %session_id, "cmd::kill_terminal_idempotent");
    let backend = service.backend();
    let sid = session_id.clone();
    let kill_reason = resolve_kill_reason(reason);
    let result =
        tauri::async_runtime::spawn_blocking(move || backend.kill_with_reason(&sid, kill_reason))
            .await
            .map_err(|e| AppError::from(e.to_string()))?;
    match result {
        Ok(()) => Ok(()),
        Err(error) if is_idempotent_kill_error(&error) => Ok(()),
        Err(error) => Err(AppError::from(error.to_string())),
    }
}

/// 终端后端客户端信息：孤儿会话对账据此判断是否可以安全 sweep。
/// in-process 时会话为本实例独占（desktopClientCount 无意义）；
/// daemon 模式下 count 缺失（旧 daemon 无控制 WS）时调用方应 fail-closed。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalBackendClientInfo {
    pub mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop_client_count: Option<usize>,
    pub claims_supported: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

#[tauri::command]
pub async fn get_terminal_daemon_client_info(
    service: State<'_, Arc<TerminalBackendState>>,
) -> AppResult<TerminalBackendClientInfo> {
    let Some(client) = service.daemon_client() else {
        return Ok(TerminalBackendClientInfo {
            mode: "in-process",
            desktop_client_count: None,
            claims_supported: false,
            daemon_generation: None,
            instance_id: None,
        });
    };
    let status = tauri::async_runtime::spawn_blocking(move || client.status())
        .await
        .map_err(|e| AppError::from(e.to_string()))??;
    Ok(TerminalBackendClientInfo {
        mode: "daemon",
        desktop_client_count: status.desktop_client_count,
        claims_supported: status.claims_supported.unwrap_or(false),
        daemon_generation: Some(status.started_at),
        instance_id: Some(cc_panes_core::services::app_instance_id().to_string()),
    })
}

#[tauri::command]
pub async fn get_terminal_adoption_snapshot(
    service: State<'_, Arc<TerminalBackendState>>,
) -> AppResult<TerminalAdoptionSnapshot> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || backend.adoption_snapshot())
        .await
        .map_err(|e| AppError::from(e.to_string()))?
}

async fn release_adoption_claim_best_effort(
    backend: Arc<dyn crate::services::TerminalBackend>,
    session_id: String,
) {
    let _ =
        tauri::async_runtime::spawn_blocking(move || backend.release_session(&session_id)).await;
}

/// 这个 CLI 对话是否已有 PTY 在跑（不论有没有桌面标签，比如手机 / 网页续接的）；有就返回它的 session id。
/// 桌面续接前先问一声：在跑就接管成标签，而不是再续接一份让对话分叉。
#[tauri::command]
pub async fn find_live_session_for_resume(
    service: State<'_, Arc<TerminalBackendState>>,
    launch_history_service: State<'_, Arc<LaunchHistoryService>>,
    cli_tool: String,
    resume_id: String,
) -> AppResult<Option<String>> {
    let resume_id = resume_id.trim().to_string();
    if resume_id.is_empty() || cli_tool.trim().is_empty() || cli_tool == "none" {
        return Ok(None);
    }
    let backend = service.backend();
    let history = launch_history_service.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        cc_panes_core::services::live_resume_session::find_live_session_for_resume(
            backend.as_ref(),
            history.as_ref(),
            &cli_tool,
            &resume_id,
        )
    })
    .await
    .map_err(|error| AppError::from(error.to_string()))?
}

// Web transfers the remote observation owner on the host. A routed backend's
// global snapshot describes the local daemon. Use the device backend directly.
fn adoption_backend(
    service: &TerminalBackendState,
    session_id: &str,
) -> Arc<dyn crate::services::TerminalBackend> {
    if let Some(remote) = service
        .remote_router()
        .and_then(|router| router.backend_for_session(session_id))
    {
        return remote;
    }
    service.local_backend()
}

#[tauri::command]
pub async fn adopt_terminal_session(
    service: State<'_, Arc<TerminalBackendState>>,
    session_restore_service: State<'_, Arc<SessionRestoreService>>,
    session_id: String,
) -> AppResult<bool> {
    adopt_terminal_session_inner(
        adoption_backend(&service, &session_id),
        session_restore_service.inner().clone(),
        session_id,
        false,
    )
    .await
}

/// 强制抢回写权限：无视另一个实例仍持有的租约（只读横幅/右键「抢回写权限」，用户确认后）。
///
/// 前任实例的续租线程下一轮拿到 409 → `terminal-claim-lost` 自行降只读。
/// 所连 daemon 过旧不支持时返回 `FORCE_CLAIM_UNSUPPORTED`，不会当成功。
#[tauri::command]
pub async fn force_adopt_terminal_session(
    service: State<'_, Arc<TerminalBackendState>>,
    session_restore_service: State<'_, Arc<SessionRestoreService>>,
    session_id: String,
) -> AppResult<bool> {
    adopt_terminal_session_inner(
        adoption_backend(&service, &session_id),
        session_restore_service.inner().clone(),
        session_id,
        true,
    )
    .await
}

async fn adopt_terminal_session_inner(
    backend: Arc<dyn crate::services::TerminalBackend>,
    session_restore_service: Arc<SessionRestoreService>,
    session_id: String,
    force: bool,
) -> AppResult<bool> {
    let adopt_backend = backend.clone();
    let sid = session_id.clone();
    let granted = tauri::async_runtime::spawn_blocking(move || {
        if force {
            adopt_backend.force_adopt_session(&sid)
        } else {
            adopt_backend.adopt_session(&sid)
        }
    })
    .await
    .map_err(|e| AppError::from(e.to_string()))??;
    if !granted || !backend.claims_supported() {
        return Ok(granted);
    }

    let snapshot_backend = backend.clone();
    let snapshot_result =
        tauri::async_runtime::spawn_blocking(move || snapshot_backend.adoption_snapshot())
            .await
            .map_err(|e| AppError::from(e.to_string()))
            .and_then(|result| result);
    let snapshot = match snapshot_result {
        Ok(snapshot) => snapshot,
        Err(error) => {
            release_adoption_claim_best_effort(backend, session_id).await;
            return Err(error);
        }
    };
    let Some(owner) = snapshot.owner_instance_id else {
        release_adoption_claim_best_effort(backend, session_id).await;
        return Err(AppError::from(
            "daemon claim snapshot omitted owner instance id",
        ));
    };
    if let Err(error) = session_restore_service.transfer_observation_owner(&session_id, &owner) {
        release_adoption_claim_best_effort(backend, session_id).await;
        return Err(AppError::from(error));
    }
    Ok(true)
}

#[tauri::command]
pub async fn release_terminal_session(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
) -> AppResult<()> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || backend.release_session(&session_id))
        .await
        .map_err(|e| AppError::from(e.to_string()))?
}

/// Cancel a launch that may still be inside blocking profile/config/WSL setup.
#[tauri::command]
pub async fn cancel_terminal_launch(
    service: State<'_, Arc<TerminalBackendState>>,
    launch_id: String,
) -> AppResult<()> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || backend.cancel_launch(&launch_id))
        .await
        .map_err(|error| AppError::from(error.to_string()))?
}

/// 提交文本到会话：先写文本，短暂等待后单独发送 Enter。
#[tauri::command]
pub async fn submit_to_session(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    text: String,
) -> AppResult<()> {
    debug!(session_id = %session_id, text_len = text.len(), "cmd::submit_to_session");
    let backend = service.backend();
    let sid = session_id.clone();
    tauri::async_runtime::spawn_blocking(move || backend.submit_text_to_session(&sid, &text))
        .await
        .map_err(|e| AppError::from(e.to_string()))?
}

/// 「重启并续接」前调用：找出当前账号（设置里的额外账号目录），把这些 Claude 会话的 transcript
/// 复制到该账号目录，使重启后的 `--resume <id>` 能续上原对话。
#[tauri::command]
pub async fn prepare_claude_relaunch(
    settings: State<'_, Arc<SettingsService>>,
    resume_ids: Vec<String>,
) -> AppResult<cc_panes_core::services::claude_account_migration::PrepareClaudeRelaunchResult> {
    let account_dirs = settings.get_settings().account_dirs;
    tauri::async_runtime::spawn_blocking(move || {
        cc_panes_core::services::claude_account_migration::prepare_claude_relaunch(
            &account_dirs,
            &resume_ids,
        )
    })
    .await
    .map_err(|e| AppError::from(e.to_string()))
}

/// 获取所有终端状态
#[tauri::command]
pub async fn get_all_terminal_status(
    service: State<'_, Arc<TerminalBackendState>>,
    orchestrator: State<'_, Arc<crate::services::OrchestratorService>>,
) -> AppResult<Vec<SessionStatusInfo>> {
    let service = Arc::clone(service.inner());
    let orchestrator = Arc::clone(orchestrator.inner());
    run_terminal_blocking(move || {
        let mut statuses = service.backend().get_all_status()?;
        orchestrator.adjust_terminal_statuses_for_query(&mut statuses);
        Ok(statuses)
    })
    .await
}

/// 获取可用 Shell 列表
#[tauri::command]
pub fn get_available_shells(service: State<'_, Arc<TerminalService>>) -> AppResult<Vec<ShellInfo>> {
    Ok(service.get_available_shells())
}

/// 获取 Windows Build Number（用于 xterm.js windowsPty 配置）
#[tauri::command]
pub fn get_windows_build_number() -> AppResult<u32> {
    Ok(terminal_service::get_windows_build_number())
}

/// 检测开发环境（Node.js + Git + WSL + CLI 工具，所有子进程调用均带 5s 超时）
/// async + spawn_blocking 防止阻塞 IPC 线程
#[tauri::command]
pub async fn check_environment(
    registry: State<'_, Arc<CliToolRegistry>>,
) -> AppResult<serde_json::Value> {
    let registry = registry.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        cc_panes_core::services::environment_check::check_environment(&registry)
    })
    .await
    .map_err(|e| AppError::from(format!("Environment check failed: {}", e)))?;
    Ok(result)
}

/// ego lite 的 `ego-browser` 命令是否已装（设置页「Agent 默认浏览器」旁的状态），只探这一个，比 check_environment 快。
#[tauri::command]
pub async fn ego_browser_status() -> AppResult<serde_json::Value> {
    tauri::async_runtime::spawn_blocking(
        cc_panes_core::services::environment_check::probe_ego_browser,
    )
    .await
    .map_err(|e| AppError::from(format!("ego-browser probe failed: {}", e)))
}

/// 列出所有已注册的 CLI 工具（含实时检测状态）
/// async + spawn_blocking 防止阻塞 IPC 线程
#[tauri::command]
pub async fn list_cli_tools(
    registry: State<'_, Arc<CliToolRegistry>>,
) -> AppResult<Vec<CliToolInfo>> {
    let registry = registry.inner().clone();
    let tools = tauri::async_runtime::spawn_blocking(move || registry.detect_all())
        .await
        .map_err(|e| AppError::from(format!("List CLI tools failed: {}", e)))?;
    Ok(tools)
}

/// 各 CLI 的结构化注入能力描述（docs/110 批 0）：前端 MCP / Skills 门控的单一来源。
#[tauri::command]
pub fn get_cli_injection_profiles(
    registry: State<'_, Arc<CliToolRegistry>>,
) -> AppResult<std::collections::BTreeMap<String, cc_cli_adapters::InjectionProfile>> {
    Ok(registry.injection_profiles())
}

/// 读取终端会话的最近输出（纯文本，ANSI 已剥离）
#[tauri::command]
pub async fn get_terminal_output(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    lines: Option<usize>,
) -> AppResult<SessionOutput> {
    let service = Arc::clone(service.inner());
    run_terminal_blocking(move || {
        debug!(session_id = %session_id, "cmd::get_terminal_output");
        service
            .backend()
            .get_session_output(&session_id, lines.unwrap_or(0))
    })
    .await
}

/// 读取终端会话最近 N 行输出。
#[tauri::command]
pub async fn get_terminal_recent_output(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    lines: Option<usize>,
) -> AppResult<SessionOutput> {
    let service = Arc::clone(service.inner());
    run_terminal_blocking(move || {
        debug!(session_id = %session_id, "cmd::get_terminal_recent_output");
        service
            .backend()
            .get_session_output(&session_id, lines.unwrap_or(0))
    })
    .await
}

/// 获取 attach-existing 所需的原始 VT replay 快照
#[tauri::command]
pub async fn get_terminal_replay_snapshot(
    app_handle: AppHandle,
    service: State<'_, Arc<TerminalBackendState>>,
    launch_history_service: State<'_, Arc<LaunchHistoryService>>,
    history_watch_manager: State<'_, Arc<HistoryWatchManager>>,
    session_id: String,
) -> AppResult<Option<TerminalReplaySnapshot>> {
    let service = Arc::clone(service.inner());
    let launch_history_service = Arc::clone(launch_history_service.inner());
    let history_watch_manager = Arc::clone(history_watch_manager.inner());
    run_terminal_blocking(move || {
        debug!(session_id = %session_id, "cmd::get_terminal_replay_snapshot");
        let backend = service.backend();
        let snapshot = backend.get_session_replay_snapshot(&session_id)?;

        if let Some(snapshot) = snapshot
            .as_ref()
            .filter(|_| {
                service.kind() == TerminalBackendKind::Daemon
                    || service.is_remote_session(&session_id)
            })
        {
            if let Ok(Some(record)) = launch_history_service.find_by_pty_session_id(&session_id) {
                if let Err(error) =
                    history_watch_manager.on_session_created(&session_id, &record.project_path)
                {
                    warn!(session_id = %session_id, error = %error, "failed to restore local history watcher");
                }
            }
            let bridge = app_handle.state::<Arc<TerminalDaemonEventBridge>>();
            bridge.start_session_after_replay(session_id, backend, snapshot);
        }

        Ok(snapshot)
    }).await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use cc_panes_core::models::{SavedSession, TerminalBufferMode, TerminalSessionProvenance};
    use cc_panes_core::repository::Database;
    use cc_panes_core::services::TerminalBackend;
    use cc_panes_core::utils::AppPaths;

    use super::*;

    struct PersistenceTestBackend {
        provenance: TerminalSessionProvenance,
        kills: Mutex<Vec<String>>,
        releases: Mutex<Vec<String>>,
    }

    impl TerminalBackend for PersistenceTestBackend {
        fn create_session(&self, _request: CreateSessionRequest) -> AppResult<String> {
            unreachable!("persistence tests do not create PTYs")
        }

        fn write(&self, _session_id: &str, _data: &str) -> AppResult<()> {
            Ok(())
        }

        fn submit_text_to_session(&self, _session_id: &str, _text: &str) -> AppResult<()> {
            Ok(())
        }

        fn resize(&self, _session_id: &str, _cols: u16, _rows: u16) -> AppResult<()> {
            Ok(())
        }

        fn kill(&self, session_id: &str) -> AppResult<()> {
            self.kills.lock().unwrap().push(session_id.to_string());
            Ok(())
        }

        fn get_all_status(&self) -> AppResult<Vec<SessionStatusInfo>> {
            Ok(Vec::new())
        }

        fn get_session_status(&self, _session_id: &str) -> AppResult<Option<SessionStatusInfo>> {
            Ok(None)
        }

        fn get_session_output(&self, session_id: &str, _lines: usize) -> AppResult<SessionOutput> {
            Ok(SessionOutput {
                exited: None,
                retained: None,
                session_id: session_id.to_string(),
                lines: Vec::new(),
            })
        }

        fn get_session_replay_snapshot(
            &self,
            _session_id: &str,
        ) -> AppResult<Option<TerminalReplaySnapshot>> {
            Ok(Some(TerminalReplaySnapshot {
                data: String::new(),
                buffer_mode: TerminalBufferMode::Normal,
            }))
        }

        fn release_session(&self, session_id: &str) -> AppResult<()> {
            self.releases.lock().unwrap().push(session_id.to_string());
            Ok(())
        }

        fn claims_supported(&self) -> bool {
            true
        }

        fn session_provenance(
            &self,
            _session_id: &str,
        ) -> AppResult<Option<TerminalSessionProvenance>> {
            Ok(Some(self.provenance.clone()))
        }
    }

    fn persistence_test_backend() -> PersistenceTestBackend {
        PersistenceTestBackend {
            provenance: TerminalSessionProvenance {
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
            },
            kills: Mutex::new(Vec::new()),
            releases: Mutex::new(Vec::new()),
        }
    }

    fn persistence_test_request(expected_saved_session_id: Option<&str>) -> CreateSessionRequest {
        serde_json::from_value(serde_json::json!({
            "projectPath": "/repo",
            "cols": 80,
            "rows": 24,
            "cliTool": "codex",
            "resumeId": "resume-1",
            "originLayoutId": "layout-current",
            "originTabId": "tab-current",
            "originTerminalPaneId": "leaf-current",
            "expectedSavedSessionId": expected_saved_session_id,
        }))
        .expect("create request")
    }

    fn persistence_test_service() -> SessionRestoreService {
        let database = Arc::new(Database::new_fallback().expect("database"));
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let app_paths = Arc::new(AppPaths::new(Some(
            std::env::temp_dir()
                .join(format!("cc-panes-terminal-command-{suffix}"))
                .to_string_lossy()
                .to_string(),
        )));
        SessionRestoreService::new(database, app_paths)
    }

    #[test]
    fn reused_session_keeps_its_existing_mutable_layout_observation() {
        let backend = persistence_test_backend();
        let service = persistence_test_service();
        let original_request = persistence_test_request(None);
        let original = SavedSession::from_creation(&original_request, &backend.provenance)
            .expect("original observation");
        service
            .save_initial_observation(&original)
            .expect("save original observation");

        let restore_request = persistence_test_request(Some("session-1"));
        persist_created_session_observation(
            &backend,
            &service,
            &restore_request,
            "session-1",
            true,
        )
        .expect("persist reused session");

        let saved = service
            .load_sessions()
            .expect("load sessions")
            .into_iter()
            .find(|session| session.session_id == "session-1")
            .expect("saved session");
        assert_eq!(saved.layout_id.as_deref(), Some("layout-origin"));
        assert_eq!(saved.tab_id, "tab-origin");
        assert_eq!(saved.terminal_pane_id.as_deref(), Some("leaf-origin"));
    }

    #[test]
    fn reused_session_persistence_cleanup_releases_without_killing_pty() {
        let backend = persistence_test_backend();

        cleanup_failed_session_persistence(&backend, "session-1", true)
            .expect("release reused session");

        assert_eq!(
            backend.releases.lock().unwrap().as_slice(),
            &["session-1".to_string()]
        );
        assert!(backend.kills.lock().unwrap().is_empty());
    }

    #[test]
    fn kill_terminal_idempotent_error_classification() {
        // 会话不存在 / 已退出视为成功，其他错误照常上报
        assert!(is_idempotent_kill_error(&AppError::NotFound(
            "Session not found: missing".into()
        )));
        assert!(is_idempotent_kill_error(&AppError::from(
            "process already exited"
        )));
        assert!(!is_idempotent_kill_error(&AppError::from(
            "permission denied"
        )));
    }

    #[test]
    fn summarize_terminal_input_counts_control_characters_without_logging_them() {
        let summary = summarize_terminal_input("\r");
        assert_eq!(summary, serde_json::json!({"charCount": 1, "utf8Bytes": 1}));
    }

    #[test]
    fn summarize_terminal_input_never_includes_input_text_or_bytes() {
        let input = "private-input-marker".repeat(30);
        let summary = summarize_terminal_input(&input);
        assert_eq!(summary.as_object().unwrap().len(), 2);
        assert_eq!(summary["charCount"], input.chars().count());
        assert_eq!(summary["utf8Bytes"], input.len());
        assert!(!summary.to_string().contains("private-input-marker"));
    }

    #[test]
    fn summarize_terminal_input_distinguishes_characters_and_utf8_bytes() {
        let input = "好".repeat(12);
        let summary = summarize_terminal_input(&input);
        assert_eq!(
            summary,
            serde_json::json!({"charCount": 12, "utf8Bytes": 36})
        );
    }
}

/// 前端声明当前不可见的会话全集（隐藏零投递闸门，docs/78 §4）。
///
/// 全量覆盖语义，daemon 按连接替换整个集合。**不保证送达**（旧 daemon 会
/// 静默丢弃、断线期间无投递），调用方不得据此放松前端 512KB 积压兜底。
#[tauri::command]
pub fn set_hidden_terminal_sessions(sessions: Vec<String>) {
    crate::services::report_hidden_sessions(sessions);
}

/// 前端报告某会话的输出已消化到哪个累计 endSeq（投递回执，docs/71 §9.2 B-5）。
///
/// 语义是"解析完**或**被任何丢弃路径丢弃"——后台标签把 chunk 收进隐藏积压同样
/// 算消化完。若跟着 checkpoint 锚点账一起在丢弃时扣住不报，后台标签会让回执永不
/// 推进，上游窗口关死、生产者永久暂停。
///
/// 累计值 + max-merge：重复投递不重复计费、乱序不倒退、丢一条下次自愈。
/// 两条后端形态都要覆盖——in-process 直接记到本进程的 TerminalService，daemon
/// 模式经 control WS 转给 daemon 进程。送不到不报错：daemon 侧 `ever_acked` 保持
/// false，闸门据此降级放行，退回今天的行为。
#[tauri::command]
pub fn ack_terminal_output(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    processed_end_seq: u64,
) {
    service
        .backend()
        .ack_terminal_output(&session_id, processed_end_seq);
    // 只在 daemon 模式转发：in-process 模式没有 control link 消费待发队列，
    // 无条件投进去会让那张 map 一直留着每个会话的最后一笔（不会无限涨，但也
    // 永远排不空——在一个专治积压的改动里留这种东西说不过去）。
    if service.kind() == TerminalBackendKind::Daemon {
        crate::services::report_output_ack(session_id, processed_end_seq);
    }
}

/// 只读投递水位快照（卡住时对照前端 ACK / park 状态）。未知会话返回 null。
#[tauri::command]
pub async fn get_terminal_flow_diagnostics(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
) -> AppResult<Option<cc_panes_core::services::terminal_output_flow::OutputFlowDiagnostics>> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || backend.get_terminal_flow_diagnostics(&session_id))
        .await
        .map_err(|error| AppError::from(error.to_string()))
}

/// 脱敏网关的会话路由状态与统计（docs/117）：只有计数，不含原文。三态——
/// `routed`（附统计）/ `notRouted`（后端确认没登记）/ `unknown`（旧 daemon、读取失败、
/// 远程设备会话等答不了的情况，前端不得当成未路由）。
#[tauri::command]
pub async fn get_terminal_redaction_stats(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
) -> AppResult<cc_panes_core::services::redact_gateway::RedactionRouteStatus> {
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || backend.get_redaction_status(&session_id))
        .await
        .map_err(|error| AppError::from(error.to_string()))
}

/// checkpoint+delta 结构化恢复快照（M3b-3）。
///
/// **照抄旧 get_terminal_replay_snapshot 的两件副作用**（M3b 设计红线）：
/// history watcher 恢复 + bridge.start_session_after_replay——轮询差分基线用
/// photo+delta 的拼接串，与旧快照坐标系一致（前缀增长在两张照片之间保持）。
/// 旧 daemon 缺路由（CHECKPOINT_UNSUPPORTED）→ 回落旧 /snapshot 包成纯 delta
/// 形状——前端消费方只有一个形状。
#[tauri::command]
pub async fn get_terminal_recovery_snapshot(
    app_handle: AppHandle,
    service: State<'_, Arc<TerminalBackendState>>,
    launch_history_service: State<'_, Arc<LaunchHistoryService>>,
    history_watch_manager: State<'_, Arc<HistoryWatchManager>>,
    session_id: String,
) -> AppResult<Option<RecoverySnapshotDto>> {
    debug!(session_id = %session_id, "cmd::get_terminal_recovery_snapshot");
    let backend = service.backend();
    // 远程设备会话同样经事件桥拉取输出（docs/111）。
    let uses_daemon =
        service.kind() == TerminalBackendKind::Daemon || service.is_remote_session(&session_id);
    let launch_history_service = launch_history_service.inner().clone();
    let history_watch_manager = history_watch_manager.inner().clone();
    // REST, JSON decoding, snapshot copies and history-watch restoration can
    // take hundreds of milliseconds. Never run them on the desktop IPC thread.
    tauri::async_runtime::spawn_blocking(move || {
    let recovery = match backend.get_session_recovery_snapshot(&session_id) {
        Ok(recovery) => recovery,
        Err(error) if error.code() == Some("CHECKPOINT_UNSUPPORTED") => {
            // 旧 daemon：回落旧端点，包成 checkpoint: None 纯 delta 形状。
            backend
                .get_session_replay_snapshot(&session_id)?
                .map(|snapshot| cc_panes_core::models::TerminalRecoverySnapshot {
                    checkpoint: None,
                    delta: snapshot.data,
                    buffer_mode: snapshot.buffer_mode,
                    end_seq: 0,
                    checkpoint_epoch: 0,
                    delta_geometry: None,
                    delta_resizes: Vec::new(),
                })
        }
        Err(error) => return Err(error),
    };

    if let Some(recovery) = recovery
        .as_ref()
        .filter(|_| uses_daemon)
    {
        if let Ok(Some(record)) = launch_history_service.find_by_pty_session_id(&session_id) {
            if let Err(error) =
                history_watch_manager.on_session_created(&session_id, &record.project_path)
            {
                warn!(session_id = %session_id, error = %error, "failed to restore local history watcher");
            }
        }
        // 轮询差分基线 = photo+delta 拼接串（与旧快照同坐标系）
        let baseline = TerminalReplaySnapshot {
            data: recovery
                .checkpoint
                .as_ref()
                .map(|cp| format!("{}{}", cp.snapshot_ansi, recovery.delta))
                .unwrap_or_else(|| recovery.delta.clone()),
            buffer_mode: recovery.buffer_mode,
        };
        let bridge = app_handle.state::<Arc<TerminalDaemonEventBridge>>();
        bridge.start_session_after_replay(session_id, backend, &baseline);
    }

    Ok(recovery.map(RecoverySnapshotDto::from))
    }).await.map_err(|error| AppError::from(error.to_string()))?
}

/// 前端上传终端画面照片（checkpoint，M3b-2）。
///
/// 经 backend 分发：daemon 模式走 REST（旧 daemon 返回 CHECKPOINT_UNSUPPORTED
/// 结构化错误，供前端 capability 探测关断）；in-process 模式直存 ReplayBuffer。
/// 拒收（stale/gap/future/epoch/too-large）是**结果**不是错误，以
/// `StoreCheckpointOutcome` 结构化返回。
#[tauri::command]
pub async fn upload_terminal_checkpoint(
    service: State<'_, Arc<TerminalBackendState>>,
    session_id: String,
    checkpoint: CheckpointDto,
) -> AppResult<crate::models::StoreCheckpointOutcome> {
    debug!(session_id = %session_id, "cmd::upload_terminal_checkpoint");
    let backend = service.backend();
    tauri::async_runtime::spawn_blocking(move || {
        backend.store_session_checkpoint(&session_id, checkpoint.into())
    })
    .await
    .map_err(|e| AppError::from(e.to_string()))?
}
