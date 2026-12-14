//! 请求级测试夹具（1.10 前置）：用生产 `build_router` 拼出完整路由（四个桥子路由换成桩），
//! 再用 `tower::ServiceExt::oneshot` 发真实 HTTP 请求。经 `test_support::*` 再导出。
use super::*;
use axum::body::Body;
use tower::ServiceExt;

/// `AppState::for_test` 的会话令牌。
pub(super) const TEST_TOKEN: &str = "test-token";

fn stub_bridge(tag: &'static str) -> Router {
    Router::new().route("/ping", get(move || async move { tag }))
}

/// 生产 `build_router`：重负载门禁用透传替身，四个桥子路由是只回自己名字的桩。
pub(super) fn rest_router(state: AppState) -> Router {
    let heavy_jobs = Arc::new(crate::services::HeavyJobGateState::new(
        state.token.clone(),
        Arc::new(crate::services::heavy_job_routes::DisabledHeavyJobEnvironment),
    ));
    build_router(
        state,
        BridgeSubRouters {
            heavy_jobs: crate::services::heavy_job_routes::router(heavy_jobs),
            acp: stub_bridge("acp"),
            mesh: stub_bridge("mesh"),
            automations: stub_bridge("automations"),
            provider_export: stub_bridge("provider-export"),
        },
    )
}

/// 一次请求的描述。`token: None` = 不带 Authorization 头。
pub(super) struct HttpCall<'a> {
    pub(super) method: &'a str,
    pub(super) path: &'a str,
    pub(super) token: Option<&'a str>,
    pub(super) headers: Vec<(&'a str, String)>,
    pub(super) body: Option<Vec<u8>>,
}

impl<'a> HttpCall<'a> {
    /// 带测试令牌的请求。
    pub(super) fn new(method: &'a str, path: &'a str) -> Self {
        Self {
            method,
            path,
            token: Some(TEST_TOKEN),
            headers: Vec::new(),
            body: None,
        }
    }

    pub(super) fn token(mut self, token: Option<&'a str>) -> Self {
        self.token = token;
        self
    }

    pub(super) fn header(mut self, name: &'a str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub(super) fn json(mut self, body: serde_json::Value) -> Self {
        self.headers
            .push(("content-type", "application/json".to_string()));
        self.body = Some(body.to_string().into_bytes());
        self
    }

    pub(super) fn raw_json(mut self, body: Vec<u8>) -> Self {
        self.headers
            .push(("content-type", "application/json".to_string()));
        self.body = Some(body);
        self
    }
}

/// 响应：状态码、头、正文文本。
pub(super) struct HttpReply {
    pub(super) status: StatusCode,
    pub(super) headers: http::HeaderMap,
    pub(super) body: String,
}

impl HttpReply {
    pub(super) fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|error| panic!("响应不是 JSON（{error}）：{}", self.body))
    }
}

pub(super) async fn http(router: &Router, call: HttpCall<'_>) -> HttpReply {
    let mut builder = Request::builder().method(call.method).uri(call.path);
    if let Some(token) = call.token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    for (name, value) in &call.headers {
        builder = builder.header(*name, value);
    }
    let request = builder
        .body(Body::from(call.body.unwrap_or_default()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 16 << 20)
        .await
        .unwrap();
    HttpReply {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).to_string(),
    }
}

/// 合法的 MCP `initialize` 请求体。
pub(super) fn mcp_initialize_body() -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "transport-test", "version": "0" },
        },
    })
}
