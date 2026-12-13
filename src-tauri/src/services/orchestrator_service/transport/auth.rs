//! REST / MCP 鉴权与限流（docs/121 1.10）：MCP 面的 Bearer 中间件、Accept 补齐，
//! REST handler 共用的 `verify_token` 与分端点限流。
use super::*;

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

/// 补全 Codex CLI 缺少的 Accept 头，避免 rmcp 1.3.0 对 POST /mcp 的 406 检查
pub(super) async fn inject_mcp_accept_headers(
    mut request: Request,
    next: middleware::Next,
) -> axum::response::Response {
    if request.uri().path().starts_with("/mcp") && request.method() == Method::POST {
        let needs_injection = request
            .headers()
            .get(http::header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .map(|v| !v.contains("application/json") || !v.contains("text/event-stream"))
            .unwrap_or(true);
        if needs_injection {
            request.headers_mut().insert(
                http::header::ACCEPT,
                http::HeaderValue::from_static("application/json, text/event-stream"),
            );
        }
    }
    next.run(request).await
}

// ============ 认证中间件 ============

pub(super) fn verify_token(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.strip_prefix("Bearer ")
                .map(|t| t == expected)
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// 分端点限流（额度见 `RestEndpoint::limit`）
pub(super) fn check_rate_limit(limiter: &RestRateLimiter, endpoint: RestEndpoint) -> bool {
    limiter.check(endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_verify_token_valid() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer abc123".parse().unwrap());
        assert!(verify_token(&headers, "abc123"));
    }

    #[test]
    fn test_verify_token_invalid() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer wrong".parse().unwrap());
        assert!(!verify_token(&headers, "abc123"));
    }

    #[test]
    fn test_verify_token_missing() {
        let headers = HeaderMap::new();
        assert!(!verify_token(&headers, "abc123"));
    }

    #[test]
    fn test_verify_token_no_bearer_prefix() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "abc123".parse().unwrap());
        assert!(!verify_token(&headers, "abc123"));
    }
}
