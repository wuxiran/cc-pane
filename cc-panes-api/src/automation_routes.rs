//! orchestrator 的 `/automations/*`：定时任务（docs/95）的远程桥 REST 面。
//!
//! 桌面与 daemon 共用同一套 AutomationService 及 REST 面。这里只做
//! 参数解析与转发；cc-panes-web 用**桥令牌**把 `/api/automations*` 反向代理到这里
//! （鉴权 + 远程只读守卫在 web 侧，与其他 `/api/*` 写接口同一套）。本地持会话令牌
//! 的进程也能调。
//!
//! 刻意**不开放硬删除**：定义自带可逆的「停用」（`POST /{id}/enabled`），远程端
//! 下线任务用它即可；删除（连同运行历史）仍只留桌面 UI（CLAUDE.md「给 MCP 开放删除前
//! 先问能不能换成可逆操作」同一判据）。
//!
//! | 方法 | 路径 | 说明 |
//! |------|------|------|
//! | GET  | `/` | 列表（updatedAt 倒序） |
//! | POST | `/` | 新建（body = AutomationDef，id 留空） |
//! | GET  | `/{id}` | 详情 |
//! | PUT  | `/{id}` | 更新（id 以路径为准，createdAt 沿用旧值） |
//! | POST | `/{id}/enabled` | `{"enabled": bool}` 启用 / 停用 |
//! | POST | `/{id}/run` | 立即运行（派发后即返回 202） |
//! | GET  | `/{id}/runs` | 运行历史（新 → 旧，最多 50 条） |

use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{Path as UrlPath, Request, State},
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use cc_panes_core::services::automation_service::{AutomationDef, AutomationService};
use cc_panes_core::utils::{AppError, AppResult};
use serde::Deserialize;
use serde_json::json;

#[derive(Clone)]
struct AutomationRouteState {
    authorize: Arc<dyn Fn(&mut Request) -> bool + Send + Sync>,
    service: Arc<AutomationService>,
}

pub fn router(
    service: Arc<AutomationService>,
    authorize: impl Fn(&mut Request) -> bool + Send + Sync + 'static,
) -> Router {
    let state = AutomationRouteState {
        authorize: Arc::new(authorize),
        service,
    };
    Router::new()
        .route("/", get(list).post(create))
        .route("/{automation_id}", get(detail).put(update))
        .route("/{automation_id}/enabled", post(set_enabled))
        .route("/{automation_id}/run", post(run_now))
        .route("/{automation_id}/runs", get(runs))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_bearer,
        ))
        .with_state(state)
}

async fn require_bearer(
    State(state): State<AutomationRouteState>,
    mut request: Request,
    next: Next,
) -> Response {
    if !(state.authorize)(&mut request) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Invalid or missing Bearer token",
        );
    }
    next.run(request).await
}

fn error_response(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"code": code, "message": message}))).into_response()
}

/// 服务层错误码 → HTTP 状态码。
pub fn status_for_code(code: &str) -> StatusCode {
    match code {
        "AUTOMATION_DESKTOP_REQUIRED" | "AUTOMATION_HOST_UNAVAILABLE" | "AUTOMATION_BUSY" => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        "AUTOMATION_NOT_FOUND" => StatusCode::NOT_FOUND,
        "AUTOMATION_BAD_ID"
        | "AUTOMATION_BAD_REQUEST"
        | "AUTOMATION_NAME_REQUIRED"
        | "AUTOMATION_PROMPT_REQUIRED"
        | "AUTOMATION_CWD_INVALID"
        | "AUTOMATION_BAD_SCHEDULE"
        | "ACP_ENGINE_UNKNOWN" => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn app_error_response(error: AppError) -> Response {
    let code = error.code().unwrap_or("AUTOMATION_ERROR").to_string();
    error_response(status_for_code(&code), &code, error.message())
}

/// 自己解析 body：axum `Json` 的拒绝是纯文本 422，客户端拿不到 `{code,message}`。
fn bad_body(error: serde_json::Error) -> Response {
    error_response(
        StatusCode::BAD_REQUEST,
        "AUTOMATION_BAD_REQUEST",
        &format!("Invalid request body: {error}"),
    )
}

/// 写操作结果：成功 → 定义本体，并通知桌面定时任务弹窗刷新。
fn saved(service: &AutomationService, result: AppResult<AutomationDef>) -> Response {
    match result {
        Ok(def) => {
            service.emit_changed();
            Json(def).into_response()
        }
        Err(error) => app_error_response(error),
    }
}

async fn list(State(state): State<AutomationRouteState>) -> Response {
    let service = state.service;
    Json(service.list()).into_response()
}

async fn create(State(state): State<AutomationRouteState>, body: Bytes) -> Response {
    let service = state.service;
    let def: AutomationDef = match serde_json::from_slice(&body) {
        Ok(def) => def,
        Err(error) => return bad_body(error),
    };
    if !def.id.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "AUTOMATION_BAD_REQUEST",
            "Use PUT /automations/{id} to update an existing automation",
        );
    }
    let result = service.save(def);
    saved(&service, result)
}

async fn detail(
    State(state): State<AutomationRouteState>,
    UrlPath(automation_id): UrlPath<String>,
) -> Response {
    let service = state.service;
    match service.get(&automation_id) {
        Ok(def) => Json(def).into_response(),
        Err(error) => app_error_response(error),
    }
}

async fn update(
    State(state): State<AutomationRouteState>,
    UrlPath(automation_id): UrlPath<String>,
    body: Bytes,
) -> Response {
    let service = state.service;
    let def: AutomationDef = match serde_json::from_slice(&body) {
        Ok(def) => def,
        Err(error) => return bad_body(error),
    };
    let result = service.update(&automation_id, def);
    saved(&service, result)
}

#[derive(Debug, Deserialize)]
struct EnabledBody {
    enabled: bool,
}

async fn set_enabled(
    State(state): State<AutomationRouteState>,
    UrlPath(automation_id): UrlPath<String>,
    body: Bytes,
) -> Response {
    let service = state.service;
    let body: EnabledBody = match serde_json::from_slice(&body) {
        Ok(body) => body,
        Err(error) => return bad_body(error),
    };
    let result = service.set_enabled(&automation_id, body.enabled);
    saved(&service, result)
}

async fn run_now(
    State(state): State<AutomationRouteState>,
    UrlPath(automation_id): UrlPath<String>,
) -> Response {
    let service = state.service;
    match service.run_now(&automation_id).await {
        Ok(()) => (StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response(),
        Err(error) => app_error_response(error),
    }
}

async fn runs(
    State(state): State<AutomationRouteState>,
    UrlPath(automation_id): UrlPath<String>,
) -> Response {
    let service = state.service;
    // 先确认定义存在：不存在的 id 回 404，而不是「空历史」。
    if let Err(error) = service.get(&automation_id) {
        return app_error_response(error);
    }
    Json(service.runs(&automation_id)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_error_codes_map_to_client_statuses() {
        assert_eq!(
            status_for_code("AUTOMATION_NOT_FOUND"),
            StatusCode::NOT_FOUND
        );
        for code in [
            "AUTOMATION_BAD_ID",
            "AUTOMATION_NAME_REQUIRED",
            "AUTOMATION_PROMPT_REQUIRED",
            "AUTOMATION_CWD_INVALID",
            "AUTOMATION_BAD_SCHEDULE",
            "ACP_ENGINE_UNKNOWN",
        ] {
            assert_eq!(status_for_code(code), StatusCode::BAD_REQUEST, "{code}");
        }
        assert_eq!(
            status_for_code("SOMETHING_ELSE"),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn malformed_body_is_a_coded_400() {
        let error = serde_json::from_slice::<EnabledBody>(b"{\"enabled\":\"yes\"}")
            .expect_err("string is not a bool");
        assert_eq!(bad_body(error).status(), StatusCode::BAD_REQUEST);
    }
}
