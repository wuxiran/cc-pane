//! REST / MCP 鉴权与限流（docs/121 1.10）：MCP 面的 Bearer 中间件、Accept 补齐，
//! REST handler 共用的 `verify_token` 与分端点限流。
use super::*;
// 与宿主无关的鉴权原语在 `crate::auth`（docs/123 S6）。
pub use crate::auth::{check_rate_limit, inject_mcp_accept_headers, verify_token};
use crate::remote_access::{decide_access, AccessDecision, AccessInput};

/// M2: 编排端口的进门中间件（挂在全部路由外层）。
///
/// - `/mcp*` 必须带有效主令牌（Bearer 或 `?token=`），REST 与桥子路由交给 handler 自己鉴权；
/// - 访客令牌只在 `/mcp` 有效，放行时插入 [`crate::remote_access::GuestCaller`]；
/// - `allowRemoteCallers` 单独开放端口时，非回环来源只认访客令牌。
///
/// 判定规则见 [`crate::remote_access::decide_access`]。
pub async fn mcp_auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: middleware::Next,
) -> axum::response::Response {
    let bearer = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::to_string);
    // 后备：从 URL query ?token=xxx 读取（Claude Code 某些版本忽略 headers — Issue #7290）
    let query_token = request.uri().query().and_then(|query| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("token="))
            .map(str::to_string)
    });
    let master_ok = verify_token(request.headers(), &state.token.current())
        || query_token
            .as_deref()
            .is_some_and(|token| state.token.matches(token));
    let guest = [bearer.as_deref(), query_token.as_deref()]
        .into_iter()
        .flatten()
        .find_map(|token| state.guest_tokens.lookup(token));
    // 监听所有网卡也不代表允许访客。两个宿主共用这道检查，旧授权不随重启复活。
    if guest.is_some()
        && !state
            .settings_service
            .get_settings()
            .orchestrator
            .allow_remote_callers
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let peer = request
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|info| info.0);
    let input = AccessInput {
        path: request.uri().path(),
        is_options: request.method() == Method::OPTIONS,
        peer,
        master_ok,
        guest,
    };
    match decide_access(input, state.remote_peers) {
        AccessDecision::Pass => {}
        AccessDecision::Guest(caller) => {
            debug!(
                launch_id = %caller.launch_id,
                device_id = %caller.device_id,
                "[orchestrator] guest MCP request"
            );
            request.extensions_mut().insert(caller);
        }
        AccessDecision::Reject(status, message) => {
            warn!(
                path = %request.uri().path(),
                peer = ?peer,
                status = status.as_u16(),
                "[orchestrator] request rejected: {message}"
            );
            return (status, Json(serde_json::json!({ "error": message }))).into_response();
        }
    }
    next.run(request).await
}
