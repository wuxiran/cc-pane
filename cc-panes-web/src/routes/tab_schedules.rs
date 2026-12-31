//! 标签定时任务（docs/127 §3）：`/api/tab-schedules*`。直接读写 data.db；到点执行、
//! 「立即运行」都由桌面的调度循环完成。
use crate::state::AppState;
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use cc_panes_core::models::tab_schedule::SetTabScheduleRequest;
use cc_panes_core::models::workbench_schedule::{ScheduleOptions, ScheduleRule};
use cc_panes_core::services::workbench::schedules::preview_schedule;
use cc_panes_core::services::TabScheduleService;
use cc_panes_core::utils::{AppError, AppResult};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    tab_id: Option<String>,
    session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EnabledBody {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct PreviewBody {
    rule: ScheduleRule,
    #[serde(default)]
    options: ScheduleOptions,
    #[serde(default)]
    count: Option<usize>,
}

fn status_for(code: &str) -> StatusCode {
    match code {
        "TAB_SCHEDULE_NOT_FOUND" | "TAB_NOT_FOUND" => StatusCode::NOT_FOUND,
        "TAB_SCHEDULE_INVALID"
        | "WORKBENCH_SCHEDULE_INVALID"
        | "AUTOMATION_BAD_SCHEDULE"
        | "TAB_SCHEDULE_NEVER_FIRES"
        | "TAB_SCHEDULE_LIMIT" => StatusCode::BAD_REQUEST,
        "TAB_SCHEDULE_CONFLICT" => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn failure(error: AppError) -> Response {
    let code = error.code().unwrap_or("TAB_SCHEDULE_ERROR").to_string();
    (
        status_for(&code),
        Json(json!({"code": code, "message": error.message()})),
    )
        .into_response()
}

/// 自己解析请求体：axum `Json` 的拒绝是纯文本，客户端拿不到 `{code, message}`。
#[allow(clippy::result_large_err)]
fn parse<T: DeserializeOwned>(body: &Bytes) -> Result<T, Response> {
    serde_json::from_slice(body).map_err(|error| {
        failure(AppError::coded(
            "TAB_SCHEDULE_INVALID",
            format!("Invalid request body: {error}"),
        ))
    })
}

async fn respond<T, F>(state: &AppState, work: F) -> Response
where
    T: Serialize + Send + 'static,
    F: FnOnce(&TabScheduleService) -> AppResult<T> + Send + 'static,
{
    let service = state.tab_schedule_service.clone();
    match tokio::task::spawn_blocking(move || work(&service)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => failure(error),
        Err(error) => failure(AppError::from(error.to_string())),
    }
}

/// 只给了会话：按会话档案找它出生的标签，顺便补上项目与 CLI。
fn resolve_target(state: &AppState, request: &mut SetTabScheduleRequest) {
    let has_tab = request
        .tab_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());
    let Some(session_id) = request.session_id.as_deref() else {
        return;
    };
    let snapshot = match state.terminal_backend.adoption_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::warn!(%error, "tab-schedules: session provenance unavailable");
            return;
        }
    };
    let Some(provenance) = snapshot.provenance.get(session_id) else {
        return;
    };
    if !has_tab {
        request.tab_id = provenance.origin_tab_id.clone();
    }
    if request.project_path.is_none() {
        request.project_path = Some(provenance.project_path.clone());
    }
    if request.cli_tool.is_none() {
        request.cli_tool = Some(provenance.cli_tool.clone());
    }
}

pub async fn list(State(state): State<AppState>, Query(query): Query<ListQuery>) -> Response {
    respond(&state, move |service| {
        service.list(query.tab_id.as_deref(), query.session_id.as_deref())
    })
    .await
}

pub async fn create(State(state): State<AppState>, body: Bytes) -> Response {
    let mut request: SetTabScheduleRequest = match parse(&body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let lookup = state.clone();
    respond(&state, move |service| {
        resolve_target(&lookup, &mut request);
        service.create(request, "phone")
    })
    .await
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let request: SetTabScheduleRequest = match parse(&body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    respond(&state, move |service| service.update(&id, request)).await
}

pub async fn set_enabled(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    let body: EnabledBody = match parse(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    respond(&state, move |service| {
        service.set_enabled(&id, body.enabled)
    })
    .await
}

pub async fn run_now(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    respond(&state, move |service| service.run_now(&id)).await
}

pub async fn runs(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    respond(&state, move |service| service.runs(&id)).await
}

pub async fn remove(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    respond(&state, move |service| {
        service.delete(&id).map(|()| json!({"ok": true}))
    })
    .await
}

pub async fn preview(body: Bytes) -> Response {
    let body: PreviewBody = match parse(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    match preview_schedule(&body.rule, &body.options, body.count.unwrap_or(3)) {
        Ok(preview) => Json(preview).into_response(),
        Err(error) => failure(error),
    }
}

#[cfg(test)]
#[path = "tab_schedules_tests.rs"]
mod tests;
