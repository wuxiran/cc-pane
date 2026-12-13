//! REST 记忆召回（docs/121 1.10）：`/api/memory/recall`（SessionStart hook 注入）。
use super::*;

pub(super) async fn handle_memory_recall(
    headers: HeaderMap,
    State(state): State<AppState>,
    Json(req): Json<MemoryRecallBody>,
) -> impl IntoResponse {
    if !verify_token(&headers, &state.token.current()) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!(ApiError {
                error: "Invalid or missing Bearer token".to_string()
            })),
        );
    }
    if !check_rate_limit(&state.last_request_times, RestEndpoint::MemoryRecall) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!(ApiError {
                error: "Rate limit exceeded".to_string()
            })),
        );
    }

    let mut project_paths = Vec::new();
    if !req.project_path.trim().is_empty() {
        project_paths.push(req.project_path.trim().to_string());
    }
    if let Some(alt) = req.alt_project_path.as_deref().map(str::trim) {
        if !alt.is_empty() && !project_paths.iter().any(|path| path == alt) {
            project_paths.push(alt.to_string());
        }
    }
    if project_paths.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!(ApiError {
                error: "projectPath is required".to_string()
            })),
        );
    }

    let min_importance = req.min_importance.unwrap_or(4).clamp(1, 5);
    let limit = req.limit.unwrap_or(5).clamp(1, 20);
    match state.memory_service.recall_for_session_start(
        req.workspace_name.as_deref(),
        &project_paths,
        min_importance,
        limit,
    ) {
        Ok(memories) => {
            let ids: Vec<String> = memories.iter().map(|memory| memory.id.clone()).collect();
            let count = ids.len();
            let context = state.memory_service.format_recall_for_injection(&memories);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "context": context,
                    "ids": ids,
                    "count": count,
                })),
            )
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!(ApiError {
                error: e.to_string()
            })),
        ),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MemoryRecallBody {
    workspace_name: Option<String>,
    project_path: String,
    alt_project_path: Option<String>,
    #[serde(default)]
    min_importance: Option<u8>,
    #[serde(default)]
    limit: Option<u32>,
}
