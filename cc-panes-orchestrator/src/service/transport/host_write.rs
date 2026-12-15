//! Desktop and companion requests are bridge-only. MCP sessions cannot call this route.
use super::*;
use cc_panes_core::services::orchestration_write::OrchestrationWrite;
use cc_panes_core::utils::AppError;

pub(super) async fn handle(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(write): Json<OrchestrationWrite>,
) -> Response {
    let bridge = state.bridge_token.current();
    if bridge.is_empty() || bridge == state.token.current() || !verify_token(&headers, &bridge) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(ApiError {
                error: "Invalid or missing Bearer token".into(),
            }),
        )
            .into_response();
    }
    let bindings = state.task_binding_service;
    let workflows = state.late_services.workflow.get();
    match tokio::task::spawn_blocking(move || write.execute(&bindings, workflows.as_deref())).await
    {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => (StatusCode::CONFLICT, Json(error)).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(AppError::from("host write task failed")),
        )
            .into_response(),
    }
}
