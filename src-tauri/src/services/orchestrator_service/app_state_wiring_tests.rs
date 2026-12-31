//! 阶段 2.6：生产接线测试——`build_router` 的路由与子路由挂载、REST 通知的默认 source、
//! `LateServices` 的解析时机与回退（§4.1e S4 留下的 TODO）。全部基于 `AppState::for_test`。
use super::test_support::*;
use super::*;
use axum::body::Body;
use tower::ServiceExt;

const TOKEN: &str = "test-token";

fn stub_bridge(tag: &'static str) -> Router {
    Router::new().route("/ping", get(move || async move { tag }))
}

fn router_with(state: AppState, bridge: BridgeSubRouters) -> Router {
    build_router(state, bridge)
}

/// 生产路由；重负载门禁用透传替身（与 `start()` 拿不到托管门禁时相同）。
fn passthrough_heavy_jobs(state: &AppState) -> Router {
    crate::services::heavy_job_routes::router(Arc::new(crate::services::HeavyJobGateState::new(
        state.token.clone(),
        Arc::new(crate::services::heavy_job_routes::DisabledHeavyJobEnvironment),
    )))
}

fn test_router(state: AppState) -> Router {
    router_with(
        state.clone(),
        BridgeSubRouters {
            heavy_jobs: passthrough_heavy_jobs(&state),
            acp: stub_bridge("acp"),
            mesh: stub_bridge("mesh"),
            automations: stub_bridge("automations"),
            provider_export: stub_bridge("provider-export"),
        },
    )
}

async fn send(
    router: &Router,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// McpHubHandler `get_info` 的 instructions 开头——响应里出现它才说明请求真的到了 Hub handler，
/// 而不是停在 rmcp 的 406/415 或 auth 中间件的 401。
const HUB_INSTRUCTIONS_PREFIX: &str = "Shared MCP servers' tools";

/// 向 `/mcp-hub` 发一个合法的 MCP `initialize`：带生产 auth 中间件要的 Bearer，
/// 以及 rmcp 1.3.0 要求（也是 `inject_mcp_accept_headers` 会补齐）的 Accept 与 JSON Content-Type。
/// 断言请求走到了 McpHubHandler 并建好了会话。
async fn assert_mcp_hub_initialize_reaches_handler(router: &Router) {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "wiring-test", "version": "0" },
        },
    });
    let request = Request::builder()
        .method("POST")
        .uri(cc_panes_core::services::mcp_hub::HUB_PATH)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let has_session = response.headers().contains_key("mcp-session-id");
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(has_session, "initialize 应建会话并回 mcp-session-id");
    assert!(
        text.contains(HUB_INSTRUCTIONS_PREFIX),
        "响应必须来自 McpHubHandler：{text}"
    );
}

fn test_app() -> TestApp {
    AppState::for_test(Arc::new(DirectiveTestBackend::default()))
}

/// `start()` 交进来的四个桥子路由挂在原来的前缀上，各归各位。
#[tokio::test]
async fn build_router_mounts_bridge_sub_routers_at_their_prefixes() {
    let app = test_app();
    let router = test_router(app.state.clone());
    for (prefix, tag) in [
        ("/acp", "acp"),
        ("/mesh", "mesh"),
        ("/automations", "automations"),
        ("/provider-export", "provider-export"),
    ] {
        let (status, body) = send(&router, "GET", &format!("{prefix}/ping"), None).await;
        assert_eq!(status, StatusCode::OK, "{prefix}");
        assert_eq!(body, tag, "{prefix} 挂错了子路由");
    }
}

/// `/api/heavy-jobs` 由 `start()` 构造好放进 `BridgeSubRouters.heavy_jobs`（docs/123 S6 第二片），
/// 经生产 `build_router`（含外层 middleware 栈）仍挂在原前缀：带令牌 `acquire` 透传；不带令牌 401；
/// 轮换后旧令牌 401、新令牌通过（门禁与 AppState 共用同一个令牌句柄，不是快照）。
#[tokio::test]
async fn build_router_serves_heavy_jobs_acquire_with_auth_and_token_rotation() {
    let app = test_app();
    let router = test_router(app.state.clone());
    let acquire = |token: Option<&'static str>| {
        HttpCall::new("POST", "/api/heavy-jobs/acquire")
            .token(token)
            .json(serde_json::json!({ "sessionId": "s1", "cmd": "cargo build", "wait": false }))
    };

    let granted = http(&router, acquire(Some(TOKEN))).await;
    assert_eq!(granted.status, StatusCode::OK, "{}", granted.body);
    assert_eq!(granted.json()["outcome"], "passthrough", "{}", granted.body);

    let anonymous = http(&router, acquire(None)).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);

    app.state.token.replace("rotated-token".to_string());
    let stale = http(&router, acquire(Some(TOKEN))).await;
    assert_eq!(stale.status, StatusCode::UNAUTHORIZED);
    let fresh = http(&router, acquire(Some("rotated-token"))).await;
    assert_eq!(fresh.status, StatusCode::OK, "{}", fresh.body);
    assert_eq!(fresh.json()["outcome"], "passthrough");
}

/// REST `/api/notifications/trigger` 经路由走到通知端口：没给 source 时默认 `"api"`，
/// 给了就原样保留；端口报错时 400 并带原错误串。
#[tokio::test]
async fn rest_trigger_notification_defaults_source_to_api_through_router() {
    let app = test_app();
    let router = test_router(app.state.clone());

    let (status, body) = send(
        &router,
        "POST",
        "/api/notifications/trigger",
        Some(serde_json::json!({ "kind": "info", "title": "hi" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = send(
        &router,
        "POST",
        "/api/notifications/trigger",
        Some(serde_json::json!({ "kind": "info", "title": "hi", "source": "ctl" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        app.notifier.calls.lock().unwrap().clone(),
        vec![
            NotifierCall::Trigger {
                kind: "info".to_string(),
                source: Some("api".to_string()),
            },
            NotifierCall::Trigger {
                kind: "info".to_string(),
                source: Some("ctl".to_string()),
            },
        ]
    );

    *app.notifier.trigger_error.lock().unwrap() = Some("notifications disabled".to_string());
    let (status, body) = send(
        &router,
        "POST",
        "/api/notifications/trigger",
        Some(serde_json::json!({ "kind": "info", "title": "hi" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["error"],
        "notifications disabled"
    );
}

/// 每个惰性服务解析时记一笔名字；全部返回「未注册」。
fn logging_late_services(log: &Arc<Mutex<Vec<&'static str>>>) -> ports::LateServices {
    macro_rules! late {
        ($name:literal) => {{
            let log = log.clone();
            ports::Late::new(move || {
                log.lock().unwrap().push($name);
                None
            })
        }};
    }
    ports::LateServices {
        workflow: late!("workflow"),
        bot_names: late!("bot_names"),
        acp_chat: late!("acp_chat"),
        transfer: late!("transfer"),
        device_tokens: late!("device_tokens"),
        github_cli: late!("github_cli"),
        cursor_bridge_hub: late!("cursor_bridge_hub"),
        notify_popup: late!("notify_popup"),
        heavy_command_recorder: late!("heavy_command_recorder"),
        session_index: late!("session_index"),
        mcp_hub: late!("mcp_hub"),
        workbench: late!("workbench"),
        tab_schedules: late!("tab_schedules"),
        orchestration_lease: late!("orchestration_lease"),
    }
}

/// 桌面专属的惰性服务（`AppState.host` 里那份），同样每次解析记一笔名字。
fn logging_desktop_late_services(
    log: &Arc<Mutex<Vec<&'static str>>>,
) -> ports::DesktopLateServices {
    macro_rules! late {
        ($name:literal) => {{
            let log = log.clone();
            ports::Late::new(move || {
                log.lock().unwrap().push($name);
                None
            })
        }};
    }
    ports::DesktopLateServices {
        bots: late!("bots"),
        bot_mesh: late!("bot_mesh"),
        heavy_job_gate: late!("heavy_job_gate"),
    }
}

/// 解析器在构造之前注入（`for_test_with_late_services`）：构造 AppState、克隆 AppState 都不
/// 解析任何惰性服务；`build_router` 只解析 McpHubService，且只解析一次（缺失时就地自建回退，
/// 不写回解析器）；之后的请求——包括真正打到 Hub handler 的 `initialize`——不再解析。
///
/// 注意这只覆盖 `AppState` 结构体本身的组装：生产 `start()` 在拼 AppState **之前**已经经
/// `late_services.cursor_bridge_hub` 解析过一次（拿不到就自建），结果直接填进
/// `AppState.cursor_bridge_hub` 字段；`for_test` 直接新建 `CursorBridgeHub`、不走这一步。
/// 所以本测试不代表生产 `start()` 全程零解析。
#[tokio::test]
async fn app_state_construction_resolves_nothing_and_build_router_resolves_mcp_hub_once() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let app = AppState::for_test_with_late_services(
        Arc::new(DirectiveTestBackend::default()),
        logging_late_services(&log),
        logging_desktop_late_services(&log),
    );
    assert!(log.lock().unwrap().is_empty(), "构造期不解析");
    let state = app.state.clone();
    assert!(log.lock().unwrap().is_empty(), "克隆不解析");

    let router = test_router(state);
    assert_eq!(log.lock().unwrap().clone(), vec!["mcp_hub"]);

    let (status, _) = send(&router, "GET", "/api/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_mcp_hub_initialize_reaches_handler(&router).await;
    assert_eq!(
        log.lock().unwrap().clone(),
        vec!["mcp_hub"],
        "请求期不再解析"
    );
}

/// McpHubService：已注册就用注册的那一份（与资源库 Hub 卡片共用缓存）；尚未注册时
/// `build_router` 就地自建回退，之后注册的不影响已建好的路由，但下一次解析能拿到。
#[tokio::test]
async fn build_router_uses_registered_mcp_hub_else_builds_fallback() {
    let slot: LateSlot<cc_panes_core::services::McpHubService> = LateSlot::default();
    let mut app = test_app();
    app.state.late_services.mcp_hub = slot.late();
    let hub = Arc::new(cc_panes_core::services::McpHubService::new(
        app.state.shared_mcp_service.clone(),
    ));

    // 尚未注册：回退自建；之后再注册，已建路由不再回头解析。
    let fallback_router = test_router(app.state.clone());
    assert_eq!(slot.resolutions(), 1);
    slot.register(hub.clone());
    let before = Arc::strong_count(&hub);
    assert_mcp_hub_initialize_reaches_handler(&fallback_router).await;
    assert_eq!(slot.resolutions(), 1, "请求期不再解析");
    assert_eq!(
        Arc::strong_count(&hub),
        before,
        "已建路由的 handler 用的是回退实例"
    );

    // 注册之后再建：解析器现查，拿到并持有注册的那一份（不是又自建一个）。
    let registered_router = test_router(app.state.clone());
    assert_eq!(slot.resolutions(), 2);
    let held_by_router = Arc::strong_count(&hub);
    assert!(
        held_by_router > before,
        "路由必须持有已注册的 McpHubService"
    );
    assert_mcp_hub_initialize_reaches_handler(&registered_router).await;
    assert_eq!(slot.resolutions(), 2, "请求期不再解析");
    assert!(
        Arc::strong_count(&hub) > held_by_router,
        "initialize 建出的 McpHubHandler 会话持有的是已注册的那一份"
    );
}
