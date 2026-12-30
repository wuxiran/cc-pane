//! 任期工具面的端到端测试（docs/123 §8.4.6 第 1 片）：真实 supervisor、真实 data.db（桌面
//! `Database::new` 迁移，daemon 以 follower 打开）、真实的编排监听（临时端口），MCP 走一个
//! 原始的 JSON-RPC over streamable-HTTP 客户端（`initialize` → `notifications/initialized` →
//! `tools/list` / `tools/call`，解析 SSE 的 `data:` 行），不给 rmcp 开 `client` feature。
//!
//! 数据目录全部是 tempdir；端口用 `reserve_port()`（`127.0.0.1:0`），不碰 47821 / 47822 /
//! 18080（`listener::bind` 在测试里遇到它们直接 panic）。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cc_cli_adapters::CliToolRegistry;
use cc_panes_core::events::EventEmitter;
use cc_panes_core::models::orchestrator_settings::OrchestratorHostMode;
use cc_panes_core::models::task_binding::CreateTaskBindingRequest;
use cc_panes_core::models::todo::CreateTodoRequest;
use cc_panes_core::repository::{TaskBindingRepository, TodoRepository};
use cc_panes_core::services::{
    ExternalSkillRegistry, InProcessTerminalBackend, LaunchProfileService, ProjectCliHooksService,
    ProviderSecretStore, ProviderService, SettingsService, SshCredentialService,
    TaskBindingService, TerminalService, TodoService, WorkspaceService,
};
use cc_panes_core::utils::orchestrator_manifest;
use cc_panes_core::utils::AppPaths;
use cc_panes_orchestrator::service::host_surface::{
    desktop_not_running_text, handover_tool_error_text, DESKTOP_OWNED_TOOLS,
};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::supervisor::{HostPhase, Release, TermEnding};
use super::supervisor_tests::{
    port_is_free, spawn, spawn_with, steal, stop, test_timings, until, wait_hosting, Env,
};
use super::surface::{HostSeed, TermIdentity, TermSurface, TermTeardown, LOST_TERM_DRAIN};
use super::*;

#[path = "acp_tests.rs"]
mod acp_tests;
#[path = "bot_tests.rs"]
mod bot_tests;
#[path = "bridge_proxy_tests.rs"]
mod bridge_proxy_tests;
#[path = "forwarding_tests.rs"]
mod forwarding_tests;
#[path = "launch_tests.rs"]
mod launch_tests;

const WAIT: Duration = Duration::from_secs(10);

// ============ 夹具 ============

/// 记下任期工具面发出的编排事件（生产是 control 下行 `orchestratorEvent`）。
#[derive(Default)]
pub(super) struct RecordingEvents {
    pub(super) events: Mutex<Vec<(String, Value)>>,
}

impl EventEmitter for RecordingEvents {
    fn emit(&self, event: &str, payload: Value) -> anyhow::Result<()> {
        self.events.lock().push((event.to_string(), payload));
        Ok(())
    }
}

/// 全部落在 `data_dir`（tempdir）里的进程级对象，与 `main.rs` 同一组构造。
pub(super) fn test_seed(data_dir: &Path) -> (Arc<HostSeed>, Arc<RecordingEvents>) {
    // 配置目录也放进 tempdir：`AppPaths::new` 会解析并创建真实的 `~/.cc-panes*`。
    let app_paths = Arc::new(AppPaths::with_config_dir(
        data_dir.join("config"),
        Some(data_dir.to_string_lossy().to_string()),
    ));
    let settings = Arc::new(SettingsService::new_with_config_path(
        data_dir.join("config.toml"),
    ));
    let provider_service = Arc::new(ProviderService::with_secret_store(
        app_paths.providers_path(),
        Arc::new(ProviderSecretStore::memory()),
    ));
    let cli_registry = Arc::new(CliToolRegistry::with_builtin_adapters());
    let ssh_credentials = Arc::new(SshCredentialService::new_memory());
    let terminal_service = Arc::new(TerminalService::new(
        settings.clone(),
        provider_service.clone(),
        app_paths.clone(),
        cli_registry.clone(),
        Arc::new(ProjectCliHooksService::new(cli_registry.clone())),
        ssh_credentials.clone(),
    ));
    let external_skill_registry = Arc::new(ExternalSkillRegistry::new(cli_registry));
    let launch_profile_service = Arc::new(LaunchProfileService::new_with_external_skill_registry(
        app_paths.launch_profiles_path(),
        external_skill_registry.clone(),
    ));
    let events = Arc::new(RecordingEvents::default());
    terminal_service.set_emitter(events.clone());
    terminal_service.set_launch_profile_service(launch_profile_service.clone());
    let terminal_backend = Arc::new(InProcessTerminalBackend::new(terminal_service.clone()));
    let daemon = crate::server::DaemonConfig::new(
        "test-token".into(),
        "127.0.0.1:0".parse().unwrap(),
        terminal_backend.clone(),
        ssh_credentials.clone(),
        Arc::new(crate::ws_emitter::WsEmitter::new()),
        data_dir.to_string_lossy().into_owned(),
    );
    terminal_service.set_notifier(Arc::new(
        crate::control_notifier::ControlSessionNotifier::new(daemon.ws_emitter()),
    ));
    let seed = Arc::new(HostSeed {
        follow_background: false,
        im_enabled: false,
        automations_enabled: false,
        acp_runtime: tokio::runtime::Handle::current(),
        acp: Arc::default(),
        acp_enabled: false,
        prepared_engines: false,
        bots_enabled: false,
        bots: Default::default(),
        control: daemon.orchestrator().clone(),
        daemon,
        workspace_service: Arc::new(WorkspaceService::new(app_paths.workspaces_dir())),
        app_paths,
        settings,
        terminal_backend,
        terminal_service,
        provider_service,
        launch_profile_service,
        external_skill_registry,
        ssh_credentials,
        events: events.clone(),
    });
    (seed, events)
}

fn golden_text() -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../cc-panes-orchestrator/testdata/mcp_tool_catalog.golden.json"),
    )
    .expect("read golden")
    .replace("\r\n", "\n")
}

// ============ 原始 HTTP / MCP 客户端 ============

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not JSON: {}", self.body))
    }

    /// SSE 里 `id` 等于给定值的那条 JSON-RPC 应答。
    fn rpc(&self, id: u64) -> Value {
        self.body
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .find(|message| message["id"] == id)
            .unwrap_or_else(|| panic!("no JSON-RPC reply {id} in {}", self.body))
    }
}

/// HTTP/1.0：没有分块编码，响应体以关连接结束（SSE 的应答流在结果发完后关闭）。
async fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
) -> Reply {
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut head = format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() {
        head.push_str("Content-Type: application/json\r\n");
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    // 一次写完：被直接拒绝的请求（403 等）服务端不读正文就关连接，正文若后到会触发 RST。
    head.push_str(&body);
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    tokio::time::timeout(WAIT, stream.read_to_end(&mut raw))
        .await
        .expect("response in time")
        .expect("read");
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: body.to_string(),
    }
}

/// 一个已初始化的 MCP 会话（某个挂载点上）。
struct Mcp {
    port: u16,
    path: String,
    token: String,
    session: String,
}

impl Mcp {
    async fn open(port: u16, mount: &str, token: &str) -> Self {
        let bearer = format!("Bearer {token}");
        let init = request(
            port,
            "POST",
            mount,
            &[
                ("Authorization", &bearer),
                ("Accept", "application/json, text/event-stream"),
            ],
            Some(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "daemon-e2e", "version": "0"},
                },
            })),
        )
        .await;
        assert_eq!(init.status, 200, "{mount} initialize: {}", init.body);
        let session = init
            .header("mcp-session-id")
            .unwrap_or_else(|| panic!("{mount}: no session id"))
            .to_string();
        let mcp = Self {
            port,
            path: mount.to_string(),
            token: token.to_string(),
            session,
        };
        let initialized = mcp
            .post(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await;
        assert!(
            (200..300).contains(&initialized.status),
            "{mount} initialized: {} {}",
            initialized.status,
            initialized.body
        );
        mcp
    }

    async fn post(&self, body: &Value) -> Reply {
        let bearer = format!("Bearer {}", self.token);
        request(
            self.port,
            "POST",
            &self.path,
            &[
                ("Authorization", &bearer),
                ("Accept", "application/json, text/event-stream"),
                ("mcp-session-id", &self.session),
            ],
            Some(body),
        )
        .await
    }

    async fn list_tools(&self) -> Value {
        let reply = self
            .post(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.rpc(2)["result"]["tools"].clone()
    }

    /// `(isError, 正文)`。
    async fn call(&self, tool: &str, arguments: Value) -> (bool, String) {
        let reply = self
            .post(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {"name": tool, "arguments": arguments},
            }))
            .await;
        assert_eq!(reply.status, 200, "{tool}: {}", reply.body);
        let response = reply.rpc(3);
        let result = &response["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool}: no text result in {response}"))
            .to_string();
        (result["isError"] == true, text)
    }
}

async fn host(env: &Env) -> (super::supervisor_tests::Running, u16, String) {
    let mut running = spawn(env);
    let (_, port) = wait_hosting(&mut running.status).await;
    let token = orchestrator_manifest::read_active_endpoint(env.data_dir())
        .expect("endpoint")
        .1;
    (running, port, token)
}

// ============ 测试 ============

/// §8.4.2 第 3 条：真实 daemon 宿主上 `/mcp`、`/mcp-full` 的 `tools/list` 与 golden 的 `core`
/// / `full` 两段逐字节相同（防挂错工具面、挂错 handler、漏挂）。
#[tokio::test]
async fn daemon_host_serves_the_golden_catalog() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let core = Mcp::open(port, "/mcp", &token).await.list_tools().await;
    let full = Mcp::open(port, "/mcp-full", &token)
        .await
        .list_tools()
        .await;
    let mut served = serde_json::Map::new();
    served.insert("core".to_string(), core);
    served.insert("full".to_string(), full);
    let mut text = serde_json::to_string_pretty(&Value::Object(served)).expect("serialize catalog");
    text.push('\n');
    let golden = golden_text();
    if text != golden {
        let line = text
            .lines()
            .zip(golden.lines())
            .position(|(served, golden)| served != golden)
            .unwrap_or(0);
        panic!(
            "daemon tools/list differs from the golden at line {}:\n served: {:?}\n golden: {:?}",
            line + 1,
            text.lines().nth(line),
            golden.lines().nth(line)
        );
    }
    stop(running).await;
}

/// 桌面侧写入绑定 / todo / 工作空间后，daemon 的只读工具从 follower（与工作空间文件）读到。
#[tokio::test]
async fn read_only_tools_answer_from_the_follower() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;

    // 「桌面」：主库上的服务，宿主已经起来之后才写。
    let bindings =
        TaskBindingService::new(Arc::new(TaskBindingRepository::new(env.desktop_db.clone())));
    let binding = bindings
        .create(
            serde_json::from_value::<CreateTaskBindingRequest>(json!({
                "title": "desktop-binding-title",
                "projectPath": "/tmp/project",
            }))
            .expect("binding request"),
        )
        .expect("desktop creates a binding");
    let todos = TodoService::new(Arc::new(TodoRepository::new(env.desktop_db.clone())));
    todos
        .create_todo(
            serde_json::from_value::<CreateTodoRequest>(json!({"title": "desktop-todo-title"}))
                .expect("todo request"),
        )
        .expect("desktop creates a todo");
    WorkspaceService::new(env.data_dir().join("workspaces"))
        .create_workspace("desktop-workspace-name", None)
        .expect("desktop creates a workspace");

    let mcp = Mcp::open(port, "/mcp-full", &token).await;
    for (tool, needle) in [
        ("query_task_bindings", "desktop-binding-title"),
        ("query_todos", "desktop-todo-title"),
        ("list_workspaces", "desktop-workspace-name"),
    ] {
        let (is_error, text) = mcp.call(tool, json!({})).await;
        assert!(!is_error, "{tool}: {text}");
        assert!(
            text.contains(needle),
            "{tool} reads the desktop's write: {text}"
        );
    }
    let (is_error, text) = mcp
        .call("find_task_binding_by_session", json!({"sessionId": "nope"}))
        .await;
    assert!(!is_error, "{text}");
    let (is_error, text) = mcp
        .call("get_task_status", json!({"bindingId": binding.id.clone()}))
        .await;
    assert!(!is_error && text.contains(&binding.id), "{text}");
    // REST 的只读路由同样在 daemon 里执行。
    let bearer = format!("Bearer {token}");
    let reply = request(
        port,
        "GET",
        "/api/sessions",
        &[("Authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let reply = request(
        port,
        "POST",
        "/api/plan/search",
        &[("Authorization", &bearer)],
        Some(&json!({"sessionId": "nobody", "projectPath": "/tmp/project", "keyword": "anything"})),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    stop(running).await;
}

#[tokio::test]
async fn daemon_writes_are_visible_on_desktop_and_close_with_the_gate() {
    let env = Env::new();
    let (running, port, token) = host(&env).await;
    let mcp = Mcp::open(port, "/mcp-full", &token).await;
    let (failed, text) = mcp
        .call("create_todo", json!({"title":"from-daemon"}))
        .await;
    assert!(!failed, "{text}");
    let (failed, text) = mcp
        .call(
            "create_task_binding",
            json!({
                "title":"from-daemon", "projectPath":env.data_dir(),"sessionId":"test-worker"
            }),
        )
        .await;
    assert!(!failed, "{text}");
    let todos = TodoService::new(Arc::new(TodoRepository::new(env.desktop_db.clone())));
    let bindings =
        TaskBindingService::new(Arc::new(TaskBindingRepository::new(env.desktop_db.clone())));
    assert_eq!(
        bindings
            .find_by_session_id("test-worker")
            .unwrap()
            .expect("binding")
            .title,
        "from-daemon"
    );
    assert_eq!(todos.query_todos(Default::default()).unwrap().total, 1);
    let (error, body) = mcp
        .call(
            "trigger_notification",
            json!({"kind":"info","title":"offline"}),
        )
        .await;
    assert!(!error && body.contains("queued_for_desktop"), "{body}");
    assert_eq!(running.control.snapshot().pending_notifications.len(), 1);
    for tool in DESKTOP_OWNED_TOOLS
        .into_iter()
        .filter(|t| *t != "trigger_notification")
    {
        let (is_error, text) = mcp.call(tool, json!({})).await;
        assert!(is_error, "{tool}");
        assert_eq!(text, desktop_not_running_text(tool), "{tool}");
    }
    let bearer = format!("Bearer {token}");
    let auth = [("Authorization", bearer.as_str())];
    let event = json!({"ccPaneEvent":"prompt-before","ptySessionId":"test-worker","payload":{"prompt":"test"}});
    let path = "/api/hook-event";
    assert_eq!(
        request(port, "POST", path, &[], Some(&event)).await.status,
        401
    );
    let reply = request(port, "POST", path, &auth, Some(&event)).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.json()["success"], true);
    let hub = Mcp::open(port, "/mcp-hub", &token).await;
    assert!(!hub.list_tools().await.as_array().unwrap().is_empty());
    running.gate.close();
    assert_eq!(
        mcp.call("create_todo", json!({"title":"must-not-land"}))
            .await,
        (true, handover_tool_error_text("create_todo"))
    );
    assert_eq!(todos.query_todos(Default::default()).unwrap().total, 1);
    assert_eq!(
        request(port, "POST", path, &auth, Some(&event))
            .await
            .status,
        503
    );
    stop(running).await;
}

/// 让出（关停）时：闸门一关，只读工具与转发给桌面的调用都回 `ORCHESTRATOR_HANDOVER`（可重试），健康检查照常。
#[tokio::test]
async fn a_closed_gate_answers_tool_calls_with_handover() {
    let env = Env::new();
    let (mut running, port, token) = host(&env).await;
    let mcp = Mcp::open(port, "/mcp-full", &token).await;
    let (is_error, _) = mcp.call("memory_stats", json!({})).await;
    assert!(!is_error, "open gate: the read runs");
    let in_flight = running.gate.enter().expect("open");
    running.shutdown.send(true).expect("alive");
    until(&mut running.status, "draining", |s| {
        matches!(s.phase, HostPhase::Draining { .. })
    })
    .await;
    let (is_error, text) = mcp.call("memory_stats", json!({})).await;
    assert!(is_error);
    assert_eq!(text, handover_tool_error_text("memory_stats"));
    let (is_error, text) = mcp.call("get_bot", json!({"bot": "b"})).await;
    assert!(is_error);
    assert_eq!(
        text,
        handover_tool_error_text("get_bot"),
        "forwarded (desktop-owned) calls are refused once the gate closes"
    );
    drop(in_flight);
    tokio::time::timeout(WAIT, running.task)
        .await
        .expect("stops")
        .expect("task");
    assert!(port_is_free(port));
}

/// 每个任期一份新的进程内状态（§8.4.1）；桥 token 与身份逐个交进去。
#[test]
fn each_term_gets_a_fresh_state() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = runtime.enter();
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    assert!(
        seed.app_paths
            .default_data_dir()
            .starts_with(env.data_dir()),
        "the test config dir is in the tempdir, never the real ~/.cc-panes*"
    );
    let db = super::db::HostDb::open(&env.db_path).expect("follower");
    let gate = super::gate::InflightGate::new();
    let identity = |bridge: &str| TermIdentity {
        token: "session-token".to_string(),
        bridge_token: bridge.to_string(),
        started_at: 42,
    };
    let first = TermSurface::build(&seed, &db, gate.clone(), identity("bridge-1")).expect("first");
    let second =
        TermSurface::build(&seed, &db, gate.clone(), identity("bridge-2")).expect("second");
    let (a, b) = (first.state(), second.state());
    assert_eq!(a.bridge_token.current(), "bridge-1");
    assert_eq!(b.bridge_token.current(), "bridge-2");
    assert_eq!(a.token.current(), "session-token");
    assert_eq!(a.started_at, 42);
    assert!(!Arc::ptr_eq(&a.tasks, &b.tasks));
    assert!(!Arc::ptr_eq(
        &a.pending_worker_reports,
        &b.pending_worker_reports
    ));
    assert!(!Arc::ptr_eq(&a.pending_directives, &b.pending_directives));
    assert!(!Arc::ptr_eq(
        &a.session_state_machine,
        &b.session_state_machine
    ));
    assert!(!Arc::ptr_eq(&a.ai_panels, &b.ai_panels));
    // 进程级对象跨任期共用。
    assert!(Arc::ptr_eq(
        &a.local_terminal_service,
        &b.local_terminal_service
    ));
    assert!(Arc::ptr_eq(&a.settings_service, &b.settings_service));
    // daemon 的端口实现：不应答前端查询，`DaemonSurfacePolicy` 不是桌面的 `AllLocal`。
    assert!(!a.ui.answers_queries());
    assert!(
        !a.host_surface.is_passthrough(),
        "the daemon never takes the desktop's passthrough fast path"
    );
    assert!(!a.host_surface.policy().is_passthrough());
    assert!(!a.host_surface.admission().is_passthrough());
    drop(first);
    drop(second);
}

/// 交接后再取得宿主：manifest 里的桥 token 换了新值（工具面拿的是同一枚，见上）。
#[tokio::test]
async fn a_new_term_publishes_a_new_bridge_token() {
    let env = Env::new();
    let mut running = spawn(&env);
    let (epoch, _) = wait_hosting(&mut running.status).await;
    let first = env.manifest().expect("manifest")["bridge"]["token"].clone();
    assert!(first.is_string(), "{first}");
    running.control.host_link().request_handover();
    until(&mut running.status, "yielded", |s| s.terms.len() == 1).await;
    let (next_epoch, _) = wait_hosting(&mut running.status).await;
    assert_eq!(next_epoch, epoch + 1);
    let second = env.manifest().expect("manifest")["bridge"]["token"].clone();
    assert!(second.is_string());
    assert_ne!(first, second, "every term mints its own bridge token");
    stop(running).await;
}

/// 一直开着的 MCP 流（GET 订阅流）不拖住拆除：租约丢了，任期在上限内结束，流被关掉，
/// 端口放开（§8.4.6 `term_runtime_shutdown_kills_open_streams`）。
#[tokio::test]
async fn term_runtime_shutdown_kills_open_streams() {
    let env = Env::new();
    let timings = HostTimings {
        heartbeat: Duration::from_secs(3600),
        listener_stop: Duration::from_secs(5),
        ..test_timings()
    };
    let mut running = spawn_with(&env, OrchestratorHostMode::Auto, timings);
    let (_, port) = wait_hosting(&mut running.status).await;
    let token = orchestrator_manifest::read_active_endpoint(env.data_dir())
        .expect("endpoint")
        .1;
    let mcp = Mcp::open(port, "/mcp", &token).await;
    // GET 订阅流：服务器端主动消息的通道，正常情况下永远不结束。
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let head = format!(
        "GET /mcp HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\
         Accept: text/event-stream\r\nmcp-session-id: {}\r\n\r\n",
        mcp.session
    );
    stream.write_all(head.as_bytes()).await.expect("write");
    let mut first = [0_u8; 12];
    tokio::time::timeout(WAIT, stream.read_exact(&mut first))
        .await
        .expect("stream headers in time")
        .expect("read");
    assert_eq!(&first, b"HTTP/1.0 200", "the stream is open");
    let mut rest = Vec::new();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), stream.read_to_end(&mut rest))
            .await
            .is_err(),
        "the subscription stream stays open while hosting"
    );

    let lost_at = std::time::Instant::now();
    steal(&env, "thief");
    let snapshot = until(&mut running.status, "lease lost", |s| s.terms.len() == 1).await;
    let teardown = lost_at.elapsed();
    assert_eq!(snapshot.terms[0].ending, TermEnding::LeaseLost);
    assert_eq!(snapshot.terms[0].release, Release::NotOwned);
    assert!(
        teardown < LOST_TERM_DRAIN * 2 + Duration::from_secs(2),
        "an open stream does not hold up the teardown: {teardown:?}"
    );
    tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut rest))
        .await
        .expect("the open stream is closed by the runtime shutdown")
        .ok();
    assert!(port_is_free(port));
    stop(running).await;
}

/// 拆除等本任期的阻塞工作跑完（Codex S8b-1 第一轮第 1 条）：`shutdown_timeout` 到点就返回，
/// 但已经在跑的 `spawn_blocking`（follower 读、调用计数写）还活着；`shutdown` 必须等它结束
/// 才返回，supervisor 才会退役 manifest、释放租约、开下一个任期。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn term_shutdown_waits_for_running_blocking_work() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    let db = super::db::HostDb::open(&env.db_path).expect("follower");
    let surface = TermSurface::build(
        &seed,
        &db,
        super::gate::InflightGate::new(),
        TermIdentity {
            token: "t".to_string(),
            bridge_token: "b".to_string(),
            started_at: 1,
        },
    )
    .expect("surface");
    let (began, finished) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (began_in, finished_in) = (began.clone(), finished.clone());
    // 一次慢的阻塞读：比拆除的上限长得多。
    drop(surface.handle().spawn_blocking(move || {
        began_in.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(800));
        finished_in.store(true, Ordering::SeqCst);
    }));
    let deadline = std::time::Instant::now() + WAIT;
    while !began.load(Ordering::SeqCst) {
        assert!(
            std::time::Instant::now() < deadline,
            "the blocking read starts"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let started = std::time::Instant::now();
    let teardown = surface.shutdown(Duration::from_millis(50), WAIT).await;
    assert_eq!(teardown, TermTeardown::Finished);
    assert!(
        finished.load(Ordering::SeqCst),
        "shutdown returned after {:?} while term work was still running",
        started.elapsed()
    );
}

/// 卡住的阻塞读（一道永远不放行的闸）：等到 `work_deadline` 就回 `Stuck`，不无限等下去
/// （Codex S8b-1 第二轮）。测试结束时才放行，好让线程退出。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_blocking_read_is_reported_at_the_deadline() {
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    let db = super::db::HostDb::open(&env.db_path).expect("follower");
    let surface = TermSurface::build(
        &seed,
        &db,
        super::gate::InflightGate::new(),
        TermIdentity {
            token: "t".to_string(),
            bridge_token: "b".to_string(),
            started_at: 1,
        },
    )
    .expect("surface");
    let (release, barrier) = std::sync::mpsc::channel::<()>();
    let (began_tx, began_rx) = std::sync::mpsc::channel::<()>();
    drop(surface.handle().spawn_blocking(move || {
        let _ = began_tx.send(());
        let _ = barrier.recv();
    }));
    began_rx.recv_timeout(WAIT).expect("the stuck read starts");
    let started = std::time::Instant::now();
    let teardown = tokio::time::timeout(
        Duration::from_secs(5),
        surface.shutdown(Duration::from_millis(50), Duration::from_millis(300)),
    )
    .await
    .expect("teardown gives up at the deadline instead of waiting forever");
    let elapsed = started.elapsed();
    assert!(
        matches!(teardown, TermTeardown::Stuck { live_threads } if live_threads >= 1),
        "{teardown:?}"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "the wait is bounded: {elapsed:?}"
    );
    drop(release);
}

#[tokio::test]
async fn drain_keeps_hook_listener_until_inflight_work_finishes() {
    let env = Env::new();
    let (seed, _) = test_seed(env.data_dir());
    let db = super::db::HostDb::open(&env.db_path).unwrap();
    let gate = super::gate::InflightGate::new();
    let surface = TermSurface::build(
        &seed,
        &db,
        gate.clone(),
        TermIdentity {
            token: "t".into(),
            bridge_token: "b".into(),
            started_at: 1,
        },
    )
    .unwrap();
    let mut bg = super::background::Background::start(&surface);
    let sm = surface.state().session_state_machine.clone();
    gate.open();
    let guard = gate.enter().unwrap();
    gate.close();
    assert!(bg.stop_tasks().await);
    sm.on_event(
        "during",
        &cc_cli_adapters::CcPaneEvent::WaitingInput,
        None,
        &json!({}),
    );
    assert_eq!(seed.control.snapshot().pending_notifications.len(), 1);
    drop(guard);
    drop(bg);
    sm.on_event(
        "after",
        &cc_cli_adapters::CcPaneEvent::WaitingInput,
        None,
        &json!({}),
    );
    assert_eq!(seed.control.snapshot().pending_notifications.len(), 1);
    assert_eq!(
        surface.shutdown(LOST_TERM_DRAIN, WAIT).await,
        TermTeardown::Finished
    );
}
#[path = "write_tests.rs"]
mod write_tests;

#[tokio::test]
async fn rotation_changes_the_serving_term_and_preserves_the_bridge() {
    let env = Env::new();
    let (running, port, old) = host(&env).await;
    let before = env.manifest().unwrap();
    let owner = running.control.host_link().rotation.read().clone().unwrap();
    let epoch = owner.fence.epoch;
    assert!(!owner.apply(epoch + 1).unwrap());
    assert!(owner.apply(epoch).unwrap());
    let (same, new) = orchestrator_manifest::read_active_endpoint(env.data_dir()).unwrap();
    assert_eq!(same, port);
    assert_ne!(old, new);
    assert_eq!(env.manifest().unwrap()["bridge"], before["bridge"]);
    for (token, expected) in [(&old, 401), (&new, 200)] {
        let bearer = format!("Bearer {token}");
        let reply = request(
            port,
            "GET",
            "/api/sessions",
            &[("Authorization", &bearer)],
            None,
        )
        .await;
        assert_eq!(reply.status, expected);
    }
    stop(running).await;
    assert!(!owner.apply(epoch).unwrap());
}

/// A degraded memory store must not acknowledge temporary writes, block unrelated
/// tools or initialize the memory schema in the main follower database.
#[tokio::test]
async fn memory_storage_failure_rejects_only_writes_and_recovers_next_term() {
    let env = Env::new();
    let settings = SettingsService::new_with_config_path(env.data_dir().join("config.toml"));
    let configure = |path: &Path| {
        let mut config = settings.get_settings();
        config.general.memory_db_path = Some(path.to_string_lossy().into_owned());
        settings.update_settings(config).unwrap();
    };
    let write = json!({"title":"remember me","content":"persist across handover","scope":"global"});
    for path in [env.db_path.as_path(), env.data_dir(), Path::new(":memory:")] {
        configure(path);
        let (running, port, token) = host(&env).await;
        let client = Mcp::open(port, "/mcp-full", &token).await;
        for (tool, args) in [
            ("memory_add", write.clone()),
            ("memory_update", json!({"id":"absent","title":"updated"})),
            ("memory_delete", json!({"id":"absent"})),
        ] {
            let (failed, text) = client.call(tool, args).await;
            assert!(failed, "{tool} unexpectedly succeeded: {text}");
            let error: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(error["code"], "MEMORY_STORAGE_UNAVAILABLE");
            assert_eq!(error["tool"], tool);
        }
        let (failed, stats) = client.call("memory_stats", json!({})).await;
        assert!(!failed);
        assert!(serde_json::from_str::<Value>(&stats).is_ok(), "{stats}");
        assert!(!client.call("list_workspaces", json!({})).await.0);
        stop(running).await;
        let tables: i64 = env
            .desktop_db
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='memories'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 0);
    }
    configure(&env.data_dir().join("real-memory.db"));
    let (running, port, token) = host(&env).await;
    let client = Mcp::open(port, "/mcp-full", &token).await;
    let (failed, stored) = client.call("memory_add", write).await;
    assert!(!failed, "{stored}");
    let id = serde_json::from_str::<Value>(&stored).unwrap()["id"].clone();
    assert!(id.is_string());
    stop(running).await;
    let (running, port, token) = host(&env).await;
    let client = Mcp::open(port, "/mcp-full", &token).await;
    let (failed, read) = client.call("memory_get", json!({"id":id})).await;
    assert!(!failed, "{read}");
    assert_eq!(
        serde_json::from_str::<Value>(&read).unwrap()["content"],
        "persist across handover"
    );
    stop(running).await;
}

#[path = "automation_tests.rs"]
mod automation_tests;

#[tokio::test]
async fn background_term_can_lose_grants_but_cannot_exceed_startup_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let (mut seed, _) = test_seed(dir.path());
    let s = Arc::get_mut(&mut seed).unwrap();
    s.follow_background = true;
    s.im_enabled = true;
    s.bots_enabled = true;
    let mut cfg = seed.settings.get_settings();
    cfg.orchestrator.background.im = true;
    cfg.orchestrator.background.bots = true;
    cfg.orchestrator.background.automations = true;
    seed.settings
        .replace_settings_verbatim(cfg.clone())
        .unwrap();
    let initial = seed.for_current_term();
    assert!(initial.im_enabled && initial.bots_enabled && !initial.automations_enabled);
    cfg.orchestrator.background.im = false;
    seed.settings.replace_settings_verbatim(cfg).unwrap();
    let next = seed.for_current_term();
    assert!(!initial.same_routes(&next));
    assert!(!next.im_enabled && next.bots_enabled);
    assert!(Arc::ptr_eq(&initial.bots, &next.bots));
    assert!(Arc::ptr_eq(&initial.acp, &next.acp));
}
