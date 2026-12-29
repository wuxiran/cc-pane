//! docs/123 S8b-0 接缝的端到端用例：经生产 `build_router` 发真实 MCP / REST 请求，
//! 换掉 `AppState` 上的三个端口（策略、进门、`UiToolHost`），看 `call_tool` 与 REST
//! middleware 的顺序和 `LocalDesktopTools` 的覆盖面。不绑端口（`tower::oneshot`）。
use super::test_support::*;
use super::*;
use cc_panes_orchestrator::service::host_surface::{
    self, Admission, AdmissionGuard, AdmissionKind, HostSurfacePolicy, RouteDisposition,
    ToolDisposition, UiToolCall, UiToolFuture, UiToolHost, Unavailable, DESKTOP_HOSTED_TOOLS,
};
use serde_json::json;

fn app() -> TestApp {
    AppState::for_test(Arc::new(DirectiveTestBackend::default()))
}

/// 记录每次调用、回固定正文的 `UiToolHost`。
#[derive(Default)]
struct RecordingUiTools {
    calls: Mutex<Vec<UiToolCall>>,
}

impl RecordingUiTools {
    fn calls(&self) -> Vec<UiToolCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl UiToolHost for RecordingUiTools {
    fn call<'a>(&'a self, _state: &'a AppState, call: UiToolCall) -> UiToolFuture<'a> {
        let text = format!("ran {}", call.tool);
        self.calls.lock().unwrap().push(call);
        Box::pin(async move { Ok(text) })
    }
}

/// 按名字给答案的策略；记录 REST 看到的 (方法, 路由模板)。
#[derive(Default)]
struct TablePolicy {
    tools: HashMap<&'static str, ToolDisposition>,
    routes: HashMap<&'static str, RouteDisposition>,
    seen_routes: Mutex<Vec<(String, String)>>,
    seen_tools: Mutex<Vec<String>>,
    /// 自称 passthrough：`HostSurface` 应走快路径、根本不问本策略。
    claims_passthrough: bool,
}

impl HostSurfacePolicy for TablePolicy {
    fn for_tool(&self, name: &str) -> ToolDisposition {
        self.seen_tools.lock().unwrap().push(name.to_string());
        self.tools
            .get(name)
            .copied()
            .unwrap_or(ToolDisposition::Local)
    }

    fn for_route(&self, method: &axum::http::Method, path: &str) -> RouteDisposition {
        self.seen_routes
            .lock()
            .unwrap()
            .push((method.to_string(), path.to_string()));
        self.routes
            .get(path)
            .copied()
            .unwrap_or(RouteDisposition::Local)
    }

    fn is_passthrough(&self) -> bool {
        self.claims_passthrough
    }
}

/// 闸门关着：`Write` 拒绝，`Exempt` 放行。
struct ClosedForWrites;

impl Admission for ClosedForWrites {
    fn enter(&self, kind: AdmissionKind) -> Option<AdmissionGuard> {
        (kind == AdmissionKind::Exempt).then(AdmissionGuard::unheld)
    }
}

/// `initialize` → `notifications/initialized`，返回会话 id。
pub(super) async fn mcp_session(router: &Router, path: &str) -> String {
    let init = http(
        router,
        HttpCall::new("POST", path).json(mcp_initialize_body()),
    )
    .await;
    assert_eq!(init.status, StatusCode::OK, "{}", init.body);
    let session = init.headers["mcp-session-id"].to_str().unwrap().to_string();
    let initialized = http(
        router,
        HttpCall::new("POST", path)
            .header("mcp-session-id", session.clone())
            .json(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
    )
    .await;
    assert!(
        initialized.status.is_success(),
        "{}: {}",
        initialized.status,
        initialized.body
    );
    session
}

/// `tools/call`，返回 JSON-RPC 应答（SSE 的 `data:` 行里 id = 2 的那条）。
pub(super) async fn mcp_call(
    router: &Router,
    path: &str,
    session: &str,
    tool: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let reply = http(
        router,
        HttpCall::new("POST", path)
            .header("mcp-session-id", session.to_string())
            .json(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": tool, "arguments": arguments},
            })),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{tool}: {}", reply.body);
    reply
        .body
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<serde_json::Value>(data.trim()).ok())
        .find(|message| message["id"] == 2)
        .unwrap_or_else(|| panic!("{tool}: no response in {}", reply.body))
}

pub(super) fn result_text(response: &serde_json::Value) -> String {
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text result: {response}"))
        .to_string()
}

/// 17 个「函数体只在桌面」的工具各一份合法参数。
fn hosted_tool_samples() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("create_bot", json!({"name": "n", "engineId": "claude"})),
        ("update_bot", json!({"bot": "b"})),
        ("get_bot", json!({"bot": "b"})),
        ("list_contacts", json!({})),
        ("message_contact", json!({"bot": "b", "text": "hi"})),
        ("open_browser_tab", json!({"url": "http://localhost:3000"})),
        (
            "browser_navigate",
            json!({"tabId": "t", "url": "http://localhost"}),
        ),
        ("browser_evaluate", json!({"tabId": "t", "js": "1"})),
        ("browser_screenshot", json!({"tabId": "t"})),
        ("browser_click", json!({"tabId": "t", "x": 1.0, "y": 2.0})),
        ("browser_list_tabs", json!({})),
        ("browser_snapshot", json!({"tabId": "t"})),
        (
            "browser_click_element",
            json!({"tabId": "t", "pageToken": "p", "elementId": 3}),
        ),
        (
            "browser_fill",
            json!({"tabId": "t", "pageToken": "p", "elementId": 3, "text": "x"}),
        ),
        (
            "browser_press_key",
            json!({"tabId": "t", "pageToken": "p", "key": "Enter"}),
        ),
        (
            "browser_scroll",
            json!({"tabId": "t", "pageToken": "p", "deltaX": 0.0, "deltaY": 5.0}),
        ),
        ("browser_close", json!({"tabId": "t"})),
    ]
}

/// §8.4.6 第 0 片：17 个桌面工具的声明在 crate 里，函数体经 `UiToolHost`；端口拿到的是
/// 工具名、工具面、原始参数，以及 MCP URL 上的 `launchId` / `acpChatId`。
#[tokio::test]
async fn desktop_owned_tools_go_through_the_port_with_the_caller_launch_id() {
    let mut app = app();
    let host = Arc::new(RecordingUiTools::default());
    app.state.ui_tools = host.clone();
    let router = rest_router(app.state.clone());

    let full = "/mcp-full?launchId=L-7&acpChatId=bot-b1";
    let session = mcp_session(&router, full).await;
    let samples = hosted_tool_samples();
    assert_eq!(samples.len(), DESKTOP_HOSTED_TOOLS.len());
    for (tool, args) in &samples {
        let response = mcp_call(&router, full, &session, tool, args.clone()).await;
        assert_eq!(result_text(&response), format!("ran {tool}"));
        assert_ne!(response["result"]["isError"], true, "{tool}");
    }
    let calls = host.calls();
    let expected: Vec<UiToolCall> = samples
        .iter()
        .map(|(tool, args)| UiToolCall {
            tool: tool.to_string(),
            surface: McpSurface::Full,
            args: args.clone(),
            caller_launch_id: Some("L-7".into()),
            caller_bot_id: Some("b1".into()),
        })
        .collect();
    assert_eq!(calls, expected);

    // core 面：工具面随挂载点走；没有身份参数时两个都是 None。
    let session = mcp_session(&router, "/mcp").await;
    let response = mcp_call(&router, "/mcp", &session, "browser_list_tabs", json!({})).await;
    assert_eq!(result_text(&response), "ran browser_list_tabs");
    let last = host.calls().pop().unwrap();
    assert_eq!(last.surface, McpSurface::Core);
    assert_eq!(last.caller_launch_id, None);
    assert_eq!(last.caller_bot_id, None);

    // 参数校验仍在 rmcp 层（按声明的参数类型），坏参数到不了端口。
    let before = host.calls().len();
    let response = mcp_call(
        &router,
        full,
        &mcp_session(&router, full).await,
        "create_bot",
        json!({"name": "n", "engineId": "claude", "remotePolicy": "full"}),
    )
    .await;
    assert!(response.get("error").is_some(), "{response}");
    assert_eq!(host.calls().len(), before);
}

/// 桌面的 `LocalDesktopTools` 执行的恰好是 `DESKTOP_OWNED_TOOLS`（S8b-3a 起从 17 个扩到 41 个）：
/// 全量目录里每个名字，不在集合里的回「不是本端口的工具」，在集合里的都有分支（空参数时
/// 解析失败或照常执行；前端往返查询由假前端立即应答）。
#[tokio::test]
async fn local_desktop_tools_cover_exactly_the_desktop_owned_set() {
    let app = app();
    app.ui.reply_with("[]");
    let catalog = McpToolHandler::router_for_surface(McpSurface::Full);
    let mut handled = Vec::new();
    for tool in catalog.list_all() {
        let name = tool.name.to_string();
        // 导入会访问真实用户配置。只核对它走共享工具分发，禁止在这里执行。
        if name == "import_shared_mcp_from_claude" {
            assert!(host_surface::CRATE_BODIED_DESKTOP_TOOLS.contains(&name.as_str()));
            handled.push(name);
            continue;
        }
        let outcome = super::desktop_tools::LocalDesktopTools
            .call(
                &app.state,
                UiToolCall {
                    tool: name.clone(),
                    surface: McpSurface::Full,
                    args: json!({}),
                    caller_launch_id: None,
                    caller_bot_id: None,
                },
            )
            .await;
        if outcome != Err(super::desktop_tools::not_a_local_desktop_tool(&name)) {
            handled.push(name);
        }
    }
    handled.sort();
    let mut owned: Vec<String> = host_surface::DESKTOP_OWNED_TOOLS
        .iter()
        .map(|s| s.to_string())
        .collect();
    owned.sort();
    assert_eq!(handled, owned);
}

/// 真实 `call_tool`：`Unavailable` 直接回 `isError`（正文逐字）；`ForwardToDesktop` 不进路由、
/// 交给端口；闸门关着回 `ORCHESTRATOR_HANDOVER`，豁免的工具照常进路由。
#[tokio::test]
async fn call_tool_applies_policy_then_admission_then_router() {
    let mut app = app();
    let host = Arc::new(RecordingUiTools::default());
    app.state.ui_tools = host.clone();
    let mut policy = TablePolicy::default();
    policy.tools.insert(
        "list_projects",
        ToolDisposition::Unavailable(Unavailable::not_yet("S8b-2")),
    );
    policy
        .tools
        .insert("list_panes", ToolDisposition::ForwardToDesktop);
    app.state.host_surface =
        host_surface::HostSurface::new(Arc::new(policy), Arc::new(host_surface::AlwaysAdmit));
    let router = rest_router(app.state.clone());
    let session = mcp_session(&router, "/mcp-full").await;

    let response = mcp_call(&router, "/mcp-full", &session, "list_projects", json!({})).await;
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result_text(&response)).unwrap(),
        json!({
            "code": "NOT_YET_IN_DAEMON_HOST",
            "retryable": false,
            "tool": "list_projects",
            "liftedBy": "S8b-2",
            "message": "the daemon is the orchestration host but this tool has not moved into it yet (route B); switch orchestrator.host to desktop to use it",
        })
    );

    // list_panes 的函数体在 crate 里（经 OrchestratorUi 查前端）；转发时不进路由，前端收不到查询。
    let response = mcp_call(&router, "/mcp-full", &session, "list_panes", json!({})).await;
    assert_eq!(result_text(&response), "ran list_panes");
    assert_eq!(host.calls().len(), 1);
    assert!(app.ui.emitted().is_empty(), "the router was not entered");

    // 闸门关着：写工具回 HANDOVER；D 里的工具豁免，照常进路由（这里经端口）。
    let mut closed = app.state.clone();
    closed.host_surface =
        host_surface::HostSurface::new(Arc::new(host_surface::AllLocal), Arc::new(ClosedForWrites));
    let router = rest_router(closed);
    let session = mcp_session(&router, "/mcp-full").await;
    let response = mcp_call(&router, "/mcp-full", &session, "memory_stats", json!({})).await;
    assert_eq!(response["result"]["isError"], true);
    let body: serde_json::Value = serde_json::from_str(&result_text(&response)).unwrap();
    assert_eq!(body["code"], "ORCHESTRATOR_HANDOVER");
    assert_eq!(body["tool"], "memory_stats");
    let response = mcp_call(
        &router,
        "/mcp-full",
        &session,
        "get_bot",
        json!({"bot": "x"}),
    )
    .await;
    assert_eq!(result_text(&response), "ran get_bot");
}

/// REST middleware：策略按路由模板（挂载点按前缀）判定，`Unavailable` 回 503；闸门关着时
/// 写路由回 503 HANDOVER，健康检查与 MCP 挂载豁免。都在鉴权之后。
#[tokio::test]
async fn rest_middleware_applies_policy_by_route_template() {
    let mut app = app();
    let mut policy = TablePolicy::default();
    policy.routes.insert(
        "/api/task-status/{task_id}",
        RouteDisposition::Unavailable(Unavailable::not_yet("S9")),
    );
    let policy = Arc::new(policy);
    app.state.host_surface =
        host_surface::HostSurface::new(policy.clone(), Arc::new(ClosedForWrites));
    let router = rest_router(app.state.clone());

    let unauthorized = http(
        &router,
        HttpCall::new("GET", "/api/task-status/abc").token(None),
    )
    .await;
    assert_eq!(unauthorized.status, StatusCode::UNAUTHORIZED, "auth first");

    let reply = http(&router, HttpCall::new("GET", "/api/task-status/abc")).await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    let body = reply.json();
    assert_eq!(body["code"], "NOT_YET_IN_DAEMON_HOST");
    assert_eq!(body["path"], "/api/task-status/{task_id}");
    assert_eq!(body["liftedBy"], "S9");

    let reply = http(
        &router,
        HttpCall::new("POST", "/api/kill-session").json(json!({"sessionId": "s1"})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reply.json()["code"], "ORCHESTRATOR_HANDOVER");

    let health = http(&router, HttpCall::new("GET", "/api/health").token(None)).await;
    assert_eq!(health.status, StatusCode::OK, "{}", health.body);
    mcp_session(&router, "/mcp").await;

    let seen = policy.seen_routes.lock().unwrap().clone();
    for expected in [
        ("GET", "/api/task-status/{task_id}"),
        ("POST", "/api/kill-session"),
        ("GET", "/api/health"),
        ("POST", "/mcp"),
    ] {
        assert!(
            seen.iter().any(|(m, p)| m == expected.0 && p == expected.1),
            "{expected:?} not in {seen:?}"
        );
    }
}

/// Codex 审 S8b-0：桌面（`AllLocal` + `AlwaysAdmit`）每次工具调用与 REST 请求只多一次分支，
/// 不问策略、不进门；任一端口不是 passthrough 就照常走策略与进门。经生产 `build_router`。
#[tokio::test]
async fn desktop_host_surface_takes_the_fast_path() {
    assert!(
        app().state.host_surface.is_passthrough(),
        "desktop AppState"
    );

    for (claims_passthrough, admission, expect_fast) in [
        (
            true,
            Arc::new(host_surface::AlwaysAdmit) as Arc<dyn Admission>,
            true,
        ),
        (
            false,
            Arc::new(host_surface::AlwaysAdmit) as Arc<dyn Admission>,
            false,
        ),
        (true, Arc::new(ClosedForWrites) as Arc<dyn Admission>, false),
    ] {
        let mut app = app();
        let policy = Arc::new(TablePolicy {
            claims_passthrough,
            ..TablePolicy::default()
        });
        app.state.host_surface = host_surface::HostSurface::new(policy.clone(), admission);
        assert_eq!(app.state.host_surface.is_passthrough(), expect_fast);
        let router = rest_router(app.state.clone());

        let health = http(&router, HttpCall::new("GET", "/api/health")).await;
        assert_eq!(health.status, StatusCode::OK, "{}", health.body);
        let session = mcp_session(&router, "/mcp-full").await;
        // `wait_for_session` 豁免进门，闸门关着也进路由；这里只看策略问没问。
        mcp_call(
            &router,
            "/mcp-full",
            &session,
            "wait_for_session",
            json!({"sessionId": "nope", "timeoutSecs": 1}),
        )
        .await;

        let routes = policy.seen_routes.lock().unwrap().len();
        let tools = policy.seen_tools.lock().unwrap().clone();
        if expect_fast {
            assert_eq!((routes, tools.len()), (0, 0), "fast path asked the policy");
        } else {
            assert!(routes > 0, "slow path skipped the route policy");
            assert_eq!(tools, vec!["wait_for_session".to_string()]);
        }
    }
}

/// §8.4.2：`LocalDesktopTools` 执行的函数体（S8b-3 起也执行 daemon 转发来的调用）不写编排表：
/// 不碰 `task_binding_service`，也不碰 `WorkflowService`。按生产代码（剔除注释与测试）扫。
#[test]
fn local_desktop_tool_bodies_never_touch_orchestration_tables() {
    use cc_panes_orchestrator::guard_scan as scan;
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/services/orchestrator_service");
    for file in [
        "desktop_tools.rs",
        "forwarded_tools.rs",
        "bot_tools.rs",
        "mesh_tools.rs",
        "ui/browser_tools.rs",
    ] {
        let source = std::fs::read_to_string(dir.join(file)).expect("read body file");
        let production = scan::production_source(&source).expect("parse body file");
        assert!(
            production.contains("fn "),
            "{file}: production view is empty"
        );
        for needle in [
            "task_binding_service",
            "late_services.workflow",
            "WorkflowService",
        ] {
            assert!(
                !production.contains(needle),
                "{file} 的函数体碰了编排表（`{needle}`）"
            );
        }
    }
}

#[tokio::test]
async fn registered_read_only_leader_is_checked_before_ui_forwarding() {
    let mut app = app();
    let host = Arc::new(RecordingUiTools::default());
    app.state.ui_tools = host.clone();
    app.state
        .launch_history_service
        .add_with_pty_session(
            "readonly-launch",
            "p",
            "/p",
            "leader-pty",
            "claude",
            "local",
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    app.state.task_binding_service.register_plan_leader(serde_json::from_value(json!({
        "sessionId":"leader-pty","projectPath":"/p","planPath":"/p/plan.md","metadata":{"readOnly":true}
    })).unwrap()).unwrap();
    let router = rest_router(app.state.clone());
    let path = "/mcp-full?launchId=readonly-launch";
    let session = mcp_session(&router, path).await;
    let response = mcp_call(
        &router,
        path,
        &session,
        "create_bot",
        json!({"name":"n","engineId":"claude"}),
    )
    .await;
    assert_eq!(response["result"]["isError"], true);
    assert!(result_text(&response).contains("只读 leader"));
    assert!(host.calls().is_empty());
}
