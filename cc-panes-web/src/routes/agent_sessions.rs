use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use cc_panes_core::models::{SessionIndexEntry, SessionIndexListParams, SessionIndexScanReport};
use cc_panes_core::services::SessionIndexService;
use cc_panes_core::services::{
    claude_session_service, codex_session_service, opencode_session_service,
};
use serde::Deserialize;

use crate::state::AppState;

const MAX_AGENT_SESSION_LIMIT: usize = 100;

fn bounded_session_limit(limit: Option<usize>, default: usize) -> usize {
    // HTTP 查询值先封顶，避免把 usize::MAX 一路传到 SQLite 并转换成负 LIMIT。
    limit.unwrap_or(default).min(MAX_AGENT_SESSION_LIMIT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSessionsQuery {
    pub project_path: String,
    pub runtime_kind: Option<String>,
    pub wsl_distro: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLimitQuery {
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexRolloutQuery {
    pub session_id: String,
    pub wsl_distro: Option<String>,
}

fn service_error(error: impl ToString) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, error.to_string())
}

pub async fn list_claude_sessions(
    Query(query): Query<ProjectSessionsQuery>,
) -> Result<Json<Vec<claude_session_service::ClaudeSession>>, (StatusCode, String)> {
    claude_session_service::list_sessions(
        &query.project_path,
        bounded_session_limit(query.limit, 10),
    )
    .map(Json)
    .map_err(service_error)
}

pub async fn list_all_claude_sessions(
    Query(query): Query<SessionLimitQuery>,
) -> Result<Json<Vec<claude_session_service::ClaudeSession>>, (StatusCode, String)> {
    claude_session_service::list_all_sessions(bounded_session_limit(query.limit, 20))
        .map(Json)
        .map_err(service_error)
}

pub async fn list_codex_sessions(
    Query(query): Query<ProjectSessionsQuery>,
) -> Result<Json<Vec<codex_session_service::CodexSession>>, (StatusCode, String)> {
    let limit = bounded_session_limit(query.limit, 10);
    let result = if query.runtime_kind.as_deref() == Some("wsl") {
        codex_session_service::list_wsl_sessions(
            &query.project_path,
            limit,
            query.wsl_distro.as_deref(),
        )
    } else {
        codex_session_service::list_sessions(&query.project_path, limit)
    };
    result.map(Json).map_err(service_error)
}

/// OpenCode 历史会话。与上面 codex 那条同形——OpenCode 的 resume 也需要先拿到
/// 会话 id，而它不像 Codex 会用 OSC 自报，只能按项目路径反查它的 SQLite 库。
pub async fn list_opencode_sessions(
    Query(query): Query<ProjectSessionsQuery>,
) -> Result<Json<Vec<opencode_session_service::OpenCodeSession>>, (StatusCode, String)> {
    let limit = bounded_session_limit(query.limit, 10);
    let result = if query.runtime_kind.as_deref() == Some("wsl") {
        opencode_session_service::list_wsl_sessions(
            &query.project_path,
            limit,
            query.wsl_distro.as_deref(),
        )
    } else {
        opencode_session_service::list_sessions(&query.project_path, limit)
    };
    result.map(Json).map_err(service_error)
}

pub fn list_session_index_with_service(
    service: &SessionIndexService,
    params: SessionIndexListParams,
) -> Result<Json<Vec<SessionIndexEntry>>, (StatusCode, String)> {
    let query = params.into_query().map_err(service_error)?;
    service
        .list_sessions(query)
        .map(Json)
        .map_err(service_error)
}

pub async fn list_session_index(
    State(state): State<AppState>,
    Query(params): Query<SessionIndexListParams>,
) -> Result<Json<Vec<SessionIndexEntry>>, (StatusCode, String)> {
    list_session_index_with_service(&state.session_index_service, params)
}

pub async fn refresh_session_index(
    State(state): State<AppState>,
) -> Result<Json<SessionIndexScanReport>, (StatusCode, String)> {
    state
        .session_index_service
        .clone()
        .refresh_session_index()
        .await
        .map(Json)
        .map_err(service_error)
}

pub async fn check_codex_rollout_exists(
    State(state): State<AppState>,
    Query(query): Query<CodexRolloutQuery>,
) -> Json<Option<bool>> {
    Json(
        state
            .session_index_service
            .codex_rollout_exists(&query.session_id, query.wsl_distro.as_deref()),
    )
}

#[cfg(test)]
#[path = "agent_sessions_tests.rs"]
mod agent_sessions_tests;

/// POST /api/agent-transcript：读 Claude / Codex 会话的对话记录（分页，`beforeMessageId` 往前翻）。
/// 手机阅读排版「往上划到顶自动加载更早的对话」用；与桌面右键「复制 → 对话（Markdown）」同一个读取器。
/// 读取失败以结果里的 `errorCode` 表达（NotFound / UnsupportedCli / InvalidSessionId…），不当 HTTP 错误。
pub async fn read_agent_transcript(
    Json(params): Json<cc_panes_core::models::ReadAgentTranscriptParams>,
) -> Result<Json<cc_panes_core::models::ReadAgentTranscriptResult>, (StatusCode, String)> {
    tokio::task::spawn_blocking(move || {
        cc_panes_core::services::agent_transcript::read_agent_transcript(params)
    })
    .await
    .map(Json)
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}
