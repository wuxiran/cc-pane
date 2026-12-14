//! REST / MCP 鉴权与限流（docs/121 1.10）：MCP 面的 Bearer 中间件、Accept 补齐，
//! REST handler 共用的 `verify_token` 与分端点限流。
use super::*;
// 与宿主无关的鉴权原语在 `cc_panes_orchestrator::auth`（docs/123 S6）。
pub(super) use cc_panes_orchestrator::auth::{
    check_rate_limit, inject_mcp_accept_headers, verify_token,
};

/// M2: MCP 路由认证中间件 — /mcp 请求必须携带有效 Bearer token
pub(super) async fn mcp_auth_middleware(
    State(state): State<AppState>,
    request: Request,
    next: middleware::Next,
) -> axum::response::Response {
    // 仅对 /mcp 路由校验 token（REST handlers 各自校验；OPTIONS 预检由 CORS 层处理）
    if request.uri().path().starts_with("/mcp") && request.method() != Method::OPTIONS {
        let header_ok = verify_token(request.headers(), &state.token.current());
        // 后备：从 URL query ?token=xxx 读取（Claude Code 某些版本忽略 headers — Issue #7290）
        let query_ok = request
            .uri()
            .query()
            .and_then(|q| q.split('&').find(|p| p.starts_with("token=")))
            .map(|p| state.token.matches(&p[6..]))
            .unwrap_or(false);

        if !header_ok && !query_ok {
            warn!("[orchestrator] MCP request rejected: invalid or missing Bearer token");
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({"error": "Invalid or missing Bearer token"})),
            )
                .into_response();
        }
    }
    next.run(request).await
}
