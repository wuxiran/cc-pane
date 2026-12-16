use crate::utils::AppResult;
use cc_panes_core::models::{
    SessionIndexEntry, SessionIndexListParams, SessionIndexQuery, SessionIndexScanReport,
};
use cc_panes_core::services::SessionIndexService;
use std::sync::Arc;
use tauri::State;

fn session_index_query(params: SessionIndexListParams) -> AppResult<SessionIndexQuery> {
    params.into_query().map_err(Into::into)
}

#[tauri::command]
pub async fn list_session_index(
    service: State<'_, Arc<SessionIndexService>>,
    params: SessionIndexListParams,
) -> AppResult<Vec<SessionIndexEntry>> {
    let service = service.inner().clone();
    let query = session_index_query(params)?;
    super::blocking::run(move || service.list_sessions(query)).await
}

/// 侧栏会话卡：按 resumeId 批量取 CLI 标题 / 首条提问（只查索引库，不读转录文件）。
#[tauri::command]
pub async fn lookup_session_index(
    service: State<'_, Arc<SessionIndexService>>,
    session_ids: Vec<String>,
) -> AppResult<Vec<SessionIndexEntry>> {
    let service = service.inner().clone();
    super::blocking::run(move || service.lookup_sessions(&session_ids)).await
}

#[tauri::command]
pub async fn refresh_session_index(
    service: State<'_, Arc<SessionIndexService>>,
) -> AppResult<SessionIndexScanReport> {
    service.inner().clone().refresh_session_index().await
}

#[tauri::command]
pub async fn check_codex_rollout_exists(
    service: State<'_, Arc<SessionIndexService>>,
    session_id: String,
    wsl_distro: Option<String>,
) -> AppResult<Option<bool>> {
    let service = service.inner().clone();
    super::blocking::run(move || {
        Ok(service.codex_rollout_exists(&session_id, wsl_distro.as_deref()))
    })
    .await
}

#[cfg(test)]
#[path = "session_index_commands_tests.rs"]
mod tests;
