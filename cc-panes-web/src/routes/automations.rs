//! 定时任务的 web 侧（docs/95）：`/api/automations*`。
//!
//! 与 ACP 移动桥同一模式：请求先过 `access_control` + `read_only_guard`（远程只读时
//! 写操作 403 `READ_ONLY`，与其他 `/api/*` 写接口一致），再用**桥令牌**原样转给桌面
//! app 内 orchestrator 的 `/automations/*`。app 不在 → 503 `ACP_HOST_UNAVAILABLE`。
//!
//! 契约内的路径只有：`/`、`/{id}`、`/{id}/enabled`、`/{id}/run`、`/{id}/runs`。
//! 没有删除：远程端只能停用（可逆），硬删除只留桌面 UI。

use axum::{
    body::Bytes,
    extract::{Extension, Path, RawQuery, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};

use super::acp::{forward, is_safe_segment, request_origin};
use crate::state::AppState;
use crate::web_auth::DeviceTokenAuth;

/// `/api/automations/...` 余下的段是否在契约内。
pub fn is_allowed_path(rest: &str) -> bool {
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        [""] => true,
        [id] => is_safe_segment(id),
        [id, action] => is_safe_segment(id) && matches!(*action, "enabled" | "run" | "runs"),
        _ => false,
    }
}

async fn proxy(
    state: AppState,
    method: Method,
    upstream: String,
    query: Option<String>,
    device: Option<Extension<DeviceTokenAuth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let origin = request_origin(&state, device.as_ref().map(|Extension(auth)| auth));
    forward(&state, method, &upstream, query, &origin, &headers, body).await
}

/// `GET|POST /api/automations`
pub async fn root(
    State(state): State<AppState>,
    method: Method,
    RawQuery(query): RawQuery,
    device: Option<Extension<DeviceTokenAuth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    proxy(
        state,
        method,
        "/automations".into(),
        query,
        device,
        headers,
        body,
    )
    .await
}

/// `ANY /api/automations/{*rest}`
pub async fn rest(
    State(state): State<AppState>,
    method: Method,
    Path(rest): Path<String>,
    RawQuery(query): RawQuery,
    device: Option<Extension<DeviceTokenAuth>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !is_allowed_path(&rest) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"code": "NOT_FOUND", "message": "Unknown automation route"})),
        )
            .into_response();
    }
    let upstream = format!("/automations/{rest}");
    proxy(state, method, upstream, query, device, headers, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_contract() {
        for ok in ["", "a-1", "a-1/enabled", "a-1/run", "a-1/runs"] {
            assert!(is_allowed_path(ok), "{ok}");
        }
        for bad in ["..", "a-1/delete", "a-1/runs/x", "a/../../mcp-full", "a-1/"] {
            assert!(!is_allowed_path(bad), "{bad}");
        }
    }
}
