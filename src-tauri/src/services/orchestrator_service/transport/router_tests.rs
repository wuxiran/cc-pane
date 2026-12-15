//! 1.10 前置：编排 Router 的请求级特征测试——鉴权（401）、令牌轮换、404/405、限流、
//! middleware 顺序，以及桥子路由凭证的生产构造。全部经生产 `build_router` 发真实请求。
//!
//! middleware 顺序（Axum 后加的 `.layer` 包在外层）：`DefaultBodyLimit` → CORS →
//! `mcp_auth_middleware` → `inject_mcp_accept_headers` → handler。能从外部观察到的是：
//! CORS 在鉴权外层（401 也带 CORS 头、预检不过鉴权）、10MB 体积上限覆盖 axum 默认 2MB、
//! 已鉴权的 `/mcp` POST 补齐 Accept。`inject` 与 `auth` 之间的先后从外部看不出来。
use super::test_support::*;
use super::*;

fn app() -> TestApp {
    AppState::for_test(Arc::new(DirectiveTestBackend::default()))
}

/// 每条 REST 路由一个「形状合法」的请求：JSON 体能过 extractor，才轮得到 handler 里的鉴权。
fn rest_route_samples() -> Vec<(&'static str, &'static str, Option<serde_json::Value>)> {
    use serde_json::json;
    vec![
        (
            "POST",
            "/api/launch-task",
            Some(json!({ "projectPath": "/nope", "prompt": "p" })),
        ),
        (
            "POST",
            "/api/retry-dispatched-task",
            Some(json!({ "bindingId": "b1" })),
        ),
        (
            "POST",
            "/api/internal/orchestration-write",
            Some(json!({"op":"delete","input":"binding"})),
        ),
        ("GET", "/api/projects", None),
        ("GET", "/api/task-status/t1", None),
        ("GET", "/api/sessions", None),
        ("GET", "/api/session-status/s1", None),
        (
            "POST",
            "/api/write-to-session",
            Some(json!({ "sessionId": "s1", "text": "x" })),
        ),
        (
            "POST",
            "/api/submit-to-session",
            Some(json!({ "sessionId": "s1", "text": "x" })),
        ),
        (
            "POST",
            "/api/kill-session",
            Some(json!({ "sessionId": "s1" })),
        ),
        (
            "POST",
            "/api/terminal/session-started",
            Some(json!({
                "launchId": "l1", "ptySessionId": "s1", "resumeSessionId": "r1",
                "cliTool": "claude", "runtimeKind": "local",
            })),
        ),
        (
            "POST",
            "/api/terminal/session-identity-cleared",
            Some(json!({ "launchId": "l1", "ptySessionId": "s1", "oldResumeSessionId": "r1" })),
        ),
        (
            "POST",
            "/api/notifications/trigger",
            Some(json!({ "kind": "info", "title": "t" })),
        ),
        ("POST", "/api/ccchan/say", Some(json!({ "text": "hi" }))),
        (
            "POST",
            "/api/hook-event",
            Some(json!({ "ccPaneEvent": "prompt-before", "ptySessionId": "s1" })),
        ),
        (
            "POST",
            "/api/task-queue/permission-request",
            Some(json!({ "ptySessionId": "s1", "payload": {} })),
        ),
        (
            "POST",
            "/api/task-queue/permission-request/wait",
            Some(json!({ "requestId": "r1" })),
        ),
        (
            "POST",
            "/api/memory/recall",
            Some(json!({ "projectPath": "/p" })),
        ),
        (
            "POST",
            "/api/plan/tag",
            Some(json!({
                "projectPath": "/p", "planPath": "/p/plan.md",
                "archivedPath": "/a/plan.md", "tag": {},
            })),
        ),
        ("GET", "/api/plan/recent?projectPath=/p", None),
        (
            "POST",
            "/api/plan/search",
            Some(json!({ "sessionId": "s1", "projectPath": "/p", "keyword": "k" })),
        ),
        (
            "POST",
            "/api/plan/archive",
            Some(json!({ "id": 1, "archived": true })),
        ),
    ]
}

fn sample_call<'a>(
    method: &'a str,
    path: &'a str,
    body: &Option<serde_json::Value>,
    token: Option<&'a str>,
) -> HttpCall<'a> {
    let call = HttpCall::new(method, path).token(token);
    match body {
        Some(body) => call.json(body.clone()),
        None => call,
    }
}

/// 每条受保护的 REST 路由：不带令牌、带错令牌都是 401；handler 自带的 JSON 错误体
/// 统一为 `Invalid or missing Bearer token`（`/wait` 只回空 401）。清单与 P0.3 的 REST
/// 路由清单一一对应（`/api/health` 例外，见下一个测试）。
#[tokio::test]
async fn every_rest_route_rejects_missing_or_wrong_token() {
    let app = app();
    let router = rest_router(app.state.clone());
    let samples = rest_route_samples();
    assert_eq!(
        samples.len() + 1,
        23,
        "与 EXPECTED_REST_ROUTES（含 health）同步"
    );
    for (method, path, body) in &samples {
        for token in [None, Some("wrong-token"), Some("")] {
            let reply = http(&router, sample_call(method, path, body, token)).await;
            assert_eq!(
                reply.status,
                StatusCode::UNAUTHORIZED,
                "{method} {path} token={token:?}: {}",
                reply.body
            );
            if *path != "/api/task-queue/permission-request/wait" {
                assert_eq!(
                    reply.json()["error"],
                    "Invalid or missing Bearer token",
                    "{method} {path}"
                );
            }
        }
    }
    // 被拒的请求没有副作用：没发通知、没推前端事件、状态机没见过这个会话。
    assert!(app.notifier.calls.lock().unwrap().is_empty());
    assert!(app.ui.emitted().is_empty());
    assert!(app.state.session_state_machine.snapshot("s1").is_none());
}

/// `/api/health` 不鉴权（cc-panes-web 与 ctl 探活用），返回服务名、pid 与启动时刻。
#[tokio::test]
async fn health_is_public_and_reports_service_identity() {
    let app = app();
    let router = rest_router(app.state.clone());
    let reply = http(&router, HttpCall::new("GET", "/api/health").token(None)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.json(),
        serde_json::json!({
            "status": "ok",
            "service": "cc-panes-orchestrator",
            "pid": std::process::id(),
            "startedAt": 0,
        })
    );
}

/// handler 的 JSON 体先由 extractor 解析，再进 handler 里的鉴权：无令牌 + 坏体
/// 拿到的是 extractor 的 4xx，而不是 401（现状，记录在案）。
#[tokio::test]
async fn json_extractor_runs_before_handler_auth() {
    let app = app();
    let router = rest_router(app.state.clone());
    let missing_body = http(
        &router,
        HttpCall::new("POST", "/api/ccchan/say").token(None),
    )
    .await;
    assert_eq!(missing_body.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let wrong_shape = http(
        &router,
        HttpCall::new("POST", "/api/ccchan/say")
            .token(None)
            .json(serde_json::json!({ "nope": 1 })),
    )
    .await;
    assert_eq!(wrong_shape.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// MCP 面（`/mcp`、`/mcp-full`、`/mcp-hub`）由 `mcp_auth_middleware` 统一鉴权：Bearer 或
/// `?token=` 任一有效即放行；都没有或都不对就 401 + JSON 错误体，请求到不了 rmcp。
#[tokio::test]
async fn mcp_surfaces_accept_bearer_or_query_token() {
    let app = app();
    let router = rest_router(app.state.clone());
    for surface in ["/mcp", "/mcp-full", "/mcp-hub"] {
        let unauthorized = http(
            &router,
            HttpCall::new("POST", surface)
                .token(None)
                .json(mcp_initialize_body()),
        )
        .await;
        assert_eq!(unauthorized.status, StatusCode::UNAUTHORIZED, "{surface}");
        assert_eq!(
            unauthorized.json()["error"],
            "Invalid or missing Bearer token"
        );

        let wrong = http(
            &router,
            HttpCall::new("POST", surface)
                .token(Some("wrong-token"))
                .json(mcp_initialize_body()),
        )
        .await;
        assert_eq!(wrong.status, StatusCode::UNAUTHORIZED, "{surface}");

        let wrong_query = format!("{surface}?token=wrong-token");
        let wrong_query = http(
            &router,
            HttpCall::new("POST", &wrong_query)
                .token(None)
                .json(mcp_initialize_body()),
        )
        .await;
        assert_eq!(wrong_query.status, StatusCode::UNAUTHORIZED, "{surface}");

        let bearer = http(
            &router,
            HttpCall::new("POST", surface).json(mcp_initialize_body()),
        )
        .await;
        assert_eq!(bearer.status, StatusCode::OK, "{surface}: {}", bearer.body);
        assert!(bearer.headers.contains_key("mcp-session-id"), "{surface}");

        let query = format!("{surface}?launchId=l1&token={TEST_TOKEN}");
        let query = http(
            &router,
            HttpCall::new("POST", &query)
                .token(None)
                .json(mcp_initialize_body()),
        )
        .await;
        assert_eq!(query.status, StatusCode::OK, "{surface}: {}", query.body);
    }
}

/// 「更换令牌」后旧令牌在下一个请求就失效、新令牌立即可用：REST handler 与 MCP 中间件
/// 都读同一个共享句柄的当前值，不需要重建路由。
#[tokio::test]
async fn token_rotation_takes_effect_on_the_next_request() {
    let app = app();
    let router = rest_router(app.state.clone());
    let sessions = || HttpCall::new("GET", "/api/sessions");
    assert_eq!(http(&router, sessions()).await.status, StatusCode::OK);

    app.state.token.replace("rotated-token".to_string());

    assert_eq!(
        http(&router, sessions()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http(&router, sessions().token(Some("rotated-token")))
            .await
            .status,
        StatusCode::OK
    );
    let old_mcp = http(
        &router,
        HttpCall::new("POST", "/mcp").json(mcp_initialize_body()),
    )
    .await;
    assert_eq!(old_mcp.status, StatusCode::UNAUTHORIZED);
    let new_mcp = http(
        &router,
        HttpCall::new("POST", "/mcp?token=rotated-token")
            .token(None)
            .json(mcp_initialize_body()),
    )
    .await;
    assert_eq!(new_mcp.status, StatusCode::OK, "{}", new_mcp.body);
}

/// 未挂载的路径 404；挂载了但方法不对 405（不经 handler，所以也不看令牌）。
#[tokio::test]
async fn unknown_paths_404_and_wrong_methods_405() {
    let app = app();
    let router = rest_router(app.state.clone());
    for path in ["/api/nope", "/api/plan", "/api/launch-task/extra", "/"] {
        let reply = http(&router, HttpCall::new("GET", path)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
    for (method, path) in [
        ("GET", "/api/launch-task"),
        ("POST", "/api/health"),
        ("DELETE", "/api/sessions"),
        ("POST", "/api/plan/recent"),
        ("GET", "/api/hook-event"),
        ("PUT", "/api/plan/archive"),
    ] {
        for token in [Some(TEST_TOKEN), None] {
            let reply = http(&router, HttpCall::new(method, path).token(token)).await;
            assert_eq!(
                reply.status,
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path} token={token:?}"
            );
        }
    }
}

/// CORS 在鉴权外层：被 401 拒掉的 `/mcp` 请求仍带 CORS 头（本机 Origin 才回显），
/// 预检 OPTIONS 不经鉴权直接由 CORS 层应答。
#[tokio::test]
async fn cors_wraps_auth_and_only_echoes_local_origins() {
    let app = app();
    let router = rest_router(app.state.clone());
    let rejected = http(
        &router,
        HttpCall::new("POST", "/mcp")
            .token(None)
            .header("origin", "http://localhost:1420")
            .json(mcp_initialize_body()),
    )
    .await;
    assert_eq!(rejected.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        rejected.headers.get("access-control-allow-origin").unwrap(),
        "http://localhost:1420"
    );

    let foreign = http(
        &router,
        HttpCall::new("POST", "/mcp")
            .token(None)
            .header("origin", "http://localhost.evil.com")
            .json(mcp_initialize_body()),
    )
    .await;
    assert_eq!(foreign.status, StatusCode::UNAUTHORIZED);
    assert!(foreign.headers.get("access-control-allow-origin").is_none());

    let preflight = http(
        &router,
        HttpCall::new("OPTIONS", "/mcp")
            .token(None)
            .header("origin", "tauri://localhost")
            .header("access-control-request-method", "POST"),
    )
    .await;
    assert_eq!(preflight.status, StatusCode::OK);
    assert_eq!(
        preflight
            .headers
            .get("access-control-allow-origin")
            .unwrap(),
        "tauri://localhost"
    );
}

/// `DefaultBodyLimit::max(10MB)` 覆盖 axum 默认的 2MB：3MB 的请求体照常处理，
/// 超过 10MB 由 Json extractor 拒成 413。
#[tokio::test]
async fn body_limit_is_ten_megabytes() {
    let app = app();
    let router = rest_router(app.state.clone());
    let body_of = |len: usize| {
        let mut body = br#"{"text":""#.to_vec();
        body.extend(std::iter::repeat_n(b'a', len));
        body.extend_from_slice(br#""}"#);
        body
    };
    let three_mb = http(
        &router,
        HttpCall::new("POST", "/api/ccchan/say").raw_json(body_of(3 << 20)),
    )
    .await;
    assert_eq!(three_mb.status, StatusCode::OK, "{}", three_mb.body);
    assert_eq!(three_mb.json()["text"].as_str().unwrap().len(), 240);

    let eleven_mb = http(
        &router,
        HttpCall::new("POST", "/api/ccchan/say").raw_json(body_of(11 << 20)),
    )
    .await;
    assert_eq!(eleven_mb.status, StatusCode::PAYLOAD_TOO_LARGE);
}

/// 已鉴权的 `/mcp` POST 缺 Accept（或 Accept 不全）时由 `inject_mcp_accept_headers` 补齐，
/// 请求能走到 rmcp 建会话；否则 rmcp 1.3.0 会回 406。
#[tokio::test]
async fn authorized_mcp_post_gets_accept_headers_injected() {
    let app = app();
    let router = rest_router(app.state.clone());
    for accept in [None, Some("application/json"), Some("text/event-stream")] {
        let mut call = HttpCall::new("POST", "/mcp").json(mcp_initialize_body());
        if let Some(accept) = accept {
            call = call.header("accept", accept);
        }
        let reply = http(&router, call).await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "accept={accept:?}: {}",
            reply.body
        );
        assert!(reply.headers.contains_key("mcp-session-id"));
    }
}

/// 限流按端点分桶、在鉴权之后、在参数校验之前：
/// - 未授权请求不消耗额度；
/// - launch-task 的第 21 个请求即使参数非法也是 429（20 个 400 之后）；
/// - ccchan 用满不影响 notifications/trigger；
/// - hook-event 不限流。
#[tokio::test]
async fn rate_limits_are_per_endpoint_after_auth_before_validation() {
    let app = app();
    let router = rest_router(app.state.clone());

    for _ in 0..30 {
        let reply = http(
            &router,
            HttpCall::new("POST", "/api/ccchan/say")
                .token(None)
                .json(serde_json::json!({ "text": "hi" })),
        )
        .await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    }
    for i in 0..20 {
        let reply = http(
            &router,
            HttpCall::new("POST", "/api/ccchan/say").json(serde_json::json!({ "text": "hi" })),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "ccchan #{i}");
    }
    let limited = http(
        &router,
        HttpCall::new("POST", "/api/ccchan/say").json(serde_json::json!({ "text": "" })),
    )
    .await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.json()["error"], "Rate limit exceeded");

    let other_bucket = http(
        &router,
        HttpCall::new("POST", "/api/notifications/trigger")
            .json(serde_json::json!({ "kind": "info", "title": "t" })),
    )
    .await;
    assert_eq!(other_bucket.status, StatusCode::OK);

    let both = serde_json::json!({ "projectPath": "/p", "prompt": "p", "resumeId": "r" });
    for i in 0..20 {
        let reply = http(
            &router,
            HttpCall::new("POST", "/api/launch-task").json(both.clone()),
        )
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "launch #{i}");
    }
    let reply = http(
        &router,
        HttpCall::new("POST", "/api/launch-task").json(both.clone()),
    )
    .await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);

    for i in 0..150 {
        let reply = http(
            &router,
            HttpCall::new("POST", "/api/hook-event").json(serde_json::json!({
                "ccPaneEvent": "tool-after",
                "ptySessionId": "hooked",
            })),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "hook #{i}");
    }
}

/// 桥子路由的生产凭证（`start()` 经 [`bridge_credentials`] 构造）：取自 AppState 的
/// 同一对令牌句柄，会话令牌 → `Session`、桥令牌 → `Proxy`；轮换任一令牌，已构造好的
/// 凭证在下一次鉴权就看到新值。
#[test]
fn bridge_credentials_share_the_state_token_handles() {
    use crate::services::bridge_auth::BridgeCaller;
    let app = app();
    let creds = bridge_credentials(&app.state);
    let classify = |token: &str| {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            "authorization",
            http::HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        creds.classify(&headers)
    };
    assert_eq!(classify(TEST_TOKEN), Some(BridgeCaller::Session));
    assert_eq!(classify("test-bridge"), Some(BridgeCaller::Proxy));
    assert_eq!(classify("nope"), None);

    app.state.token.replace("rotated-session".to_string());
    app.state.bridge_token.replace("rotated-bridge".to_string());
    assert_eq!(classify(TEST_TOKEN), None);
    assert_eq!(classify("test-bridge"), None);
    assert_eq!(classify("rotated-session"), Some(BridgeCaller::Session));
    assert_eq!(classify("rotated-bridge"), Some(BridgeCaller::Proxy));
}

#[tokio::test]
async fn bridge_reconcile_uses_the_host_backend_to_keep_live_workers_running() {
    use cc_panes_core::services::orchestration_write::WRITE_PATH;
    use serde_json::json;
    let backend = Arc::new(DirectiveTestBackend::default());
    backend.set_status("active", SessionStatus::Idle);
    let app = AppState::for_test(backend);
    let service = &app.state.task_binding_service;
    let leader = service
        .register_plan_leader(
            serde_json::from_value(json!({
                "planPath": "/project/plan.md", "projectPath": "/project", "sessionId": "leader"
            }))
            .unwrap(),
        )
        .unwrap();
    for id in ["active", "gone"] {
        service
            .register_plan_worker(
                serde_json::from_value(json!({
                    "leaderId": leader.id, "projectPath": "/project", "sessionId": id
                }))
                .unwrap(),
            )
            .unwrap();
    }
    let router = rest_router(app.state.clone());
    let reply = http(
        &router,
        HttpCall::new("POST", WRITE_PATH)
            .token(Some("test-bridge"))
            .json(json!({"op":"reconcile","input":[{"leaderId":leader.id},false]})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    for (id, expected) in [("active", "running"), ("gone", "waiting")] {
        assert_eq!(
            service
                .find_by_session_id(id)
                .unwrap()
                .unwrap()
                .status
                .as_str(),
            expected
        );
    }
}
