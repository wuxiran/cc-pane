//! REST / MCP 鉴权原语（docs/121 1.10；docs/123 S6 搬入）：MCP 面的 Accept 补齐、
//! REST handler 共用的 `verify_token` 与分端点限流。依赖 `AppState` 的 Bearer 中间件留在宿主。
use crate::rest_rate_limit::{RestEndpoint, RestRateLimiter};
use axum::{
    extract::Request,
    http::{self, HeaderMap, Method},
    middleware,
};

/// 补全 Codex CLI 缺少的 Accept 头，避免 rmcp 1.3.0 对 POST /mcp 的 406 检查
pub async fn inject_mcp_accept_headers(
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

pub fn verify_token(headers: &HeaderMap, expected: &str) -> bool {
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
pub fn check_rate_limit(limiter: &RestRateLimiter, endpoint: RestEndpoint) -> bool {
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
