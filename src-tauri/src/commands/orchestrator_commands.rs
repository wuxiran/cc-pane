use crate::services::orchestrator_service::{AiPanel, OrchestratorStatus};
use crate::services::OrchestratorService;
use crate::utils::error::{AppError, AppResult};
use cc_panes_core::models::ai_panel::{AiPanelSummary, StoredAiPanel};
use cc_panes_core::repository::AiPanelRepository;
use std::sync::Arc;
use tauri::State;

use crate::services::{orchestrator_service::OrchestratorLifecycle, TerminalBackendState};
use crate::utils::AppPaths;
use cc_panes_core::utils::orchestrator_manifest;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveHostStatus {
    #[serde(flatten)]
    status: OrchestratorStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    epoch: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    coordinated: bool,
}

#[tauri::command]
pub fn get_orchestrator_port(
    orchestrator: State<'_, Arc<OrchestratorService>>,
    app_paths: State<'_, Arc<AppPaths>>,
) -> AppResult<Option<u16>> {
    if orchestrator.coordinated() {
        return Ok(
            orchestrator_manifest::read_active_endpoint(app_paths.data_dir()).map(|(port, _)| port),
        );
    }
    Ok(orchestrator.port())
}

/// Query the serving process. Do not use a dormant desktop's local listener
/// status or assume a manifest remaining on disk is proof of liveness.
#[tauri::command]
pub async fn get_orchestrator_status(
    orchestrator: State<'_, Arc<OrchestratorService>>,
    backend: State<'_, Arc<TerminalBackendState>>,
    app_paths: State<'_, Arc<AppPaths>>,
) -> AppResult<ActiveHostStatus> {
    let mut status = ActiveHostStatus {
        status: orchestrator.status(),
        host: None,
        epoch: None,
        coordinated: orchestrator.coordinated(),
    };
    if !status.coordinated {
        return Ok(status);
    }
    let (pid, started_at) = orchestrator.manifest_identity();
    let client = backend.daemon_client();
    let dir = app_paths.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        // An obsolete ready event is not proof that this desktop still owns the port.
        if status.status.port.is_some() {
            status.status = OrchestratorStatus::default();
        }
        let file = dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
        let Some(raw) = std::fs::read_to_string(&file).ok() else {
            return status;
        };
        let Some((port, _)) = orchestrator_manifest::parse_endpoint(&raw) else {
            return status;
        };
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return status;
        };
        if manifest["lifecycle"] == "stopped"
            || !cc_panes_core::services::terminal_service::local_orchestrator_endpoint_reachable(
                port, &dir,
            )
        {
            return status;
        }
        let local = manifest["pid"] == pid && manifest["startedAt"] == started_at;
        if local {
            status.host = Some("desktop");
        } else {
            let remote = client.and_then(|client| {
                client
                    .with_timeout(std::time::Duration::from_secs(1))
                    .status()
                    .ok()
            });
            if let Some(daemon) = remote.filter(|s| manifest["pid"] == s.pid) {
                let Some(detail) = daemon
                    .orchestrator
                    .filter(|h| h.host && h.phase == "hosting" && h.port == Some(port))
                else {
                    return status;
                };
                status.epoch = detail.lease_epoch;
                status.host = Some("daemon");
            } else {
                status.host = Some("peer");
            }
        }
        if std::fs::read_to_string(file).ok().as_ref() != Some(&raw) {
            status.host = None;
            status.epoch = None;
            return status;
        }
        status.status = OrchestratorStatus {
            lifecycle: OrchestratorLifecycle::Ready,
            port: Some(port),
            ..Default::default()
        };
        status
    })
    .await
    .map_err(|e| AppError::from(e.to_string()))
}

#[tauri::command]
pub fn get_orchestrator_token(
    orchestrator: State<'_, Arc<OrchestratorService>>,
    app_paths: State<'_, Arc<AppPaths>>,
) -> AppResult<String> {
    if orchestrator.coordinated() {
        return Ok(
            orchestrator_manifest::read_active_endpoint(app_paths.data_dir())
                .map(|(_, token)| token)
                .unwrap_or_default(),
        );
    }
    Ok(orchestrator.token())
}

/// 无 sessionId 表示前端监听已就绪，请求补播；有 sessionId 表示已落位。
#[tauri::command]
pub async fn report_orchestrator_launch(
    link: State<'_, Arc<crate::services::TerminalDaemonControlLink>>,
    session_id: Option<String>,
    tab_id: Option<String>,
) -> AppResult<()> {
    link.report_launch(session_id, tab_id).await;
    Ok(())
}

/// 前端响应 MCP 查询请求
#[tauri::command]
pub fn respond_orchestrator_query(
    orchestrator: State<'_, Arc<OrchestratorService>>,
    request_id: String,
    data: String,
) -> AppResult<()> {
    crate::services::orchestrator_service::ports::deliver_frontend_reply(
        &orchestrator.pending_queries(),
        &request_id,
        data,
    );
    Ok(())
}

/// 获取当前进程内仍打开的 AI 面板，供前端启动时补领。
#[tauri::command]
pub fn list_ai_panels(
    orchestrator: State<'_, Arc<OrchestratorService>>,
) -> AppResult<Vec<AiPanel>> {
    Ok(orchestrator.list_ai_panels())
}

/// 列出全部历史 AI 面板摘要（不含正文），供右侧 Dock 按工作空间分组展示。
#[tauri::command]
pub fn list_ai_panel_history(
    repo: State<'_, Arc<AiPanelRepository>>,
) -> AppResult<Vec<AiPanelSummary>> {
    repo.list_summaries().map_err(AppError::from)
}

/// 按需取单个历史面板的正文。
///
/// 列表刻意不带 content（单个上限 256 KiB，历史又不自动清理），
/// 用户点开某一条时才拉这一条的正文。
#[tauri::command]
pub fn get_ai_panel_content(
    repo: State<'_, Arc<AiPanelRepository>>,
    panel_id: String,
) -> AppResult<Option<StoredAiPanel>> {
    repo.get(&panel_id).map_err(AppError::from)
}

/// 用户显式删除一条历史面板。历史不自动清理，这是唯一的删除入口。
#[tauri::command]
pub fn delete_ai_panel(
    repo: State<'_, Arc<AiPanelRepository>>,
    orchestrator: State<'_, Arc<OrchestratorService>>,
    panel_id: String,
) -> AppResult<bool> {
    orchestrator
        .delete_ai_panel(repo.inner().as_ref(), &panel_id)
        .map_err(AppError::from)
}

/// 记录 sandbox iframe 经宿主白名单校验后的用户操作事件。
#[tauri::command]
pub fn record_ai_panel_event(
    orchestrator: State<'_, Arc<OrchestratorService>>,
    panel_id: String,
    action: String,
    payload: Option<serde_json::Value>,
) -> AppResult<()> {
    orchestrator
        .record_ai_panel_event(&panel_id, &action, payload)
        .map_err(AppError::from)
}

/// Retry through the same durable dispatcher used by MCP, preserving launch context.
#[tauri::command]
pub async fn retry_dispatched_task(
    orchestrator: State<'_, Arc<OrchestratorService>>,
    binding_id: String,
) -> AppResult<cc_panes_core::models::task_binding::TaskBinding> {
    orchestrator
        .retry_dispatched_task(&binding_id)
        .await
        .map_err(AppError::from)
}
