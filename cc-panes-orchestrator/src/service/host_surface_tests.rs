//! S8b-0 接缝的单元测试（docs/123 §8.4.6 第 0 片）：策略短路、进门、豁免、转发期限、
//! 调用方身份提取、`answers_queries`。需要完整 `AppState` 的端到端用例在 src-tauri
//! （`host_surface_desktop_tests.rs`）。
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 记录进门次数与种类；`open = false` 时拒绝。
struct CountingAdmission {
    open: bool,
    entered: Mutex<Vec<AdmissionKind>>,
}

impl CountingAdmission {
    fn new(open: bool) -> Self {
        Self {
            open,
            entered: Mutex::new(Vec::new()),
        }
    }

    fn entered(&self) -> Vec<AdmissionKind> {
        self.entered.lock().unwrap().clone()
    }
}

impl Admission for CountingAdmission {
    fn enter(&self, kind: AdmissionKind) -> Option<AdmissionGuard> {
        self.entered.lock().unwrap().push(kind);
        self.open.then(AdmissionGuard::unheld)
    }
}

/// 固定答案的策略。
struct FixedPolicy(ToolDisposition, RouteDisposition);

impl HostSurfacePolicy for FixedPolicy {
    fn for_tool(&self, _name: &str) -> ToolDisposition {
        self.0
    }

    fn for_route(&self, _method: &Method, _path: &str) -> RouteDisposition {
        self.1
    }
}

fn result_text(result: &rmcp::model::CallToolResult) -> String {
    result.content[0]
        .as_text()
        .expect("text content")
        .text
        .clone()
}

#[test]
fn policy_hook_short_circuits_before_admission_and_router() {
    let unavailable = Unavailable::not_yet("S9");
    let policy = FixedPolicy(
        ToolDisposition::Unavailable(unavailable),
        RouteDisposition::Local,
    );
    let admission = CountingAdmission::new(true);
    let ToolPreflight::Reject(result) = tool_preflight(&policy, &admission, "dispatch_task") else {
        panic!("Unavailable must reject before the router");
    };
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result_text(&result)).unwrap(),
        serde_json::json!({
            "code": "NOT_YET_IN_DAEMON_HOST",
            "retryable": false,
            "tool": "dispatch_task",
            "liftedBy": "S9",
            "message": "the daemon is the orchestration host but this tool has not moved into it yet (route B); switch orchestrator.host to desktop to use it",
        })
    );
    assert!(admission.entered().is_empty(), "rejected calls never enter");
}

#[test]
fn closed_admission_returns_orchestrator_handover() {
    let admission = CountingAdmission::new(false);
    let ToolPreflight::Reject(result) = tool_preflight(&AllLocal, &admission, "memory_add") else {
        panic!("a closed gate must reject");
    };
    assert_eq!(result.is_error, Some(true));
    let body: serde_json::Value = serde_json::from_str(&result_text(&result)).unwrap();
    assert_eq!(body["code"], ORCHESTRATOR_HANDOVER);
    assert_eq!(body["retryable"], true);
    assert_eq!(body["tool"], "memory_add");
    assert_eq!(admission.entered(), vec![AdmissionKind::Write]);
}

#[test]
fn exempt_tools_do_not_enter_the_gate() {
    let admission = CountingAdmission::new(true);
    for tool in ["wait_for_session", "message_contact", "browser_list_tabs"] {
        assert!(matches!(
            tool_preflight(&AllLocal, &admission, tool),
            ToolPreflight::Proceed { forward: false, .. }
        ));
    }
    assert!(matches!(
        tool_preflight(&AllLocal, &admission, "write_to_session"),
        ToolPreflight::Proceed { forward: false, .. }
    ));
    assert_eq!(
        admission.entered(),
        vec![
            AdmissionKind::Exempt,
            AdmissionKind::Exempt,
            AdmissionKind::Exempt,
            AdmissionKind::Write,
        ]
    );
    for tool in DESKTOP_OWNED_TOOLS {
        assert_eq!(tool_admission_kind(tool), AdmissionKind::Exempt, "{tool}");
    }
}

/// Calls the policy forwards to the desktop are admitted as `Forwarded` (the
/// long reply wait as `ForwardedWait`), so a draining host refuses new ones.
#[test]
fn forwarded_calls_use_the_forwarded_admission_kinds() {
    let policy = FixedPolicy(ToolDisposition::ForwardToDesktop, RouteDisposition::Local);
    let closed = CountingAdmission::new(false);
    for tool in ["gh_pr_merge", "ccchan_say", "message_contact"] {
        let ToolPreflight::Reject(result) = tool_preflight(&policy, &closed, tool) else {
            panic!("{tool}: a closed gate refuses a new forwarded call");
        };
        assert!(
            result_text(&result).contains(ORCHESTRATOR_HANDOVER),
            "{tool}"
        );
    }
    assert_eq!(
        closed.entered(),
        vec![
            AdmissionKind::Forwarded,
            AdmissionKind::Forwarded,
            AdmissionKind::ForwardedWait,
        ]
    );
}

#[test]
fn forward_disposition_skips_the_router() {
    let policy = FixedPolicy(ToolDisposition::ForwardToDesktop, RouteDisposition::Local);
    assert!(matches!(
        tool_preflight(&policy, &AlwaysAdmit, "list_panes"),
        ToolPreflight::Proceed { forward: true, .. }
    ));
}

#[test]
fn desktop_policy_and_admission_are_neutral() {
    for tool in DESKTOP_OWNED_TOOLS
        .iter()
        .chain(["dispatch_task", "memory_add"].iter())
    {
        assert_eq!(AllLocal.for_tool(tool), ToolDisposition::Local);
        assert!(matches!(
            tool_preflight(&AllLocal, &AlwaysAdmit, tool),
            ToolPreflight::Proceed { forward: false, .. }
        ));
    }
    for (method, path) in [
        (Method::POST, "/api/launch-task"),
        (Method::GET, "/api/health"),
        (Method::POST, "/mcp"),
    ] {
        assert_eq!(AllLocal.for_route(&method, path), RouteDisposition::Local);
        assert!(route_preflight(&AllLocal, &AlwaysAdmit, &method, path).is_ok());
    }
}

#[test]
fn route_preflight_rejects_unavailable_routes_and_a_closed_gate() {
    let policy = FixedPolicy(
        ToolDisposition::Local,
        RouteDisposition::Unavailable(Unavailable::not_yet("S11")),
    );
    let admission = CountingAdmission::new(true);
    let body = route_preflight(&policy, &admission, &Method::POST, "/acp")
        .err()
        .expect("unavailable route");
    assert_eq!(body["code"], NOT_YET_IN_DAEMON_HOST);
    assert_eq!(body["retryable"], false);
    assert_eq!(body["path"], "/acp");
    assert_eq!(body["liftedBy"], "S11");
    assert!(admission.entered().is_empty());

    let closed = CountingAdmission::new(false);
    let body = route_preflight(&AllLocal, &closed, &Method::POST, "/api/kill-session")
        .err()
        .expect("closed gate");
    assert_eq!(body["code"], ORCHESTRATOR_HANDOVER);
    assert_eq!(body["retryable"], true);
    assert_eq!(closed.entered(), vec![AdmissionKind::Write]);
}

#[test]
fn route_exemptions_cover_health_long_poll_and_mcp_mounts() {
    for (method, path) in [
        (Method::GET, "/api/health"),
        (Method::POST, "/api/task-queue/permission-request/wait"),
        (Method::POST, "/mcp"),
        (Method::GET, "/mcp-full"),
        (Method::POST, cc_panes_core::services::mcp_hub::HUB_PATH),
    ] {
        assert_eq!(
            route_admission_kind(&method, path),
            AdmissionKind::Exempt,
            "{method} {path}"
        );
    }
    for (method, path) in [
        (Method::POST, "/api/task-queue/permission-request"),
        (Method::POST, "/api/hook-event"),
        (Method::GET, "/api/health/x"),
    ] {
        assert_eq!(
            route_admission_kind(&method, path),
            AdmissionKind::Write,
            "{method} {path}"
        );
    }
}

#[test]
fn nested_matched_paths_reduce_to_their_mount() {
    assert_eq!(
        mount_or_route("/mcp/{*__private__axum_nest_tail_param}"),
        "/mcp"
    );
    assert_eq!(
        mount_or_route("/api/task-status/{task_id}"),
        "/api/task-status/{task_id}"
    );
    assert_eq!(mount_or_route("/mcp"), "/mcp");
}

#[test]
fn desktop_owned_sets_are_consistent() {
    let mut owned = DESKTOP_OWNED_TOOLS.to_vec();
    owned.sort_unstable();
    owned.dedup();
    assert_eq!(owned.len(), DESKTOP_OWNED_TOOLS.len(), "duplicate in D");
    let mut hosted = DESKTOP_HOSTED_TOOLS.to_vec();
    hosted.sort_unstable();
    hosted.dedup();
    assert_eq!(hosted.len(), DESKTOP_HOSTED_TOOLS.len());
    for tool in DESKTOP_HOSTED_TOOLS {
        assert!(DESKTOP_OWNED_TOOLS.contains(&tool), "{tool} ∉ D");
    }
}

#[test]
fn forward_deadlines_cover_every_desktop_owned_tool() {
    let mut keys: Vec<&str> = FORWARD_DEADLINES.iter().map(|(name, _)| *name).collect();
    keys.sort_unstable();
    let mut owned = DESKTOP_OWNED_TOOLS.to_vec();
    owned.sort_unstable();
    assert_eq!(keys, owned);
    let none = serde_json::json!({});
    for tool in DESKTOP_OWNED_TOOLS {
        assert!(forward_deadline(tool, &none).is_some(), "{tool}");
    }
    assert_eq!(forward_deadline("memory_add", &none), None);
    assert_eq!(
        forward_deadline("browser_snapshot", &none),
        Some(std::time::Duration::from_secs(14))
    );
}

#[test]
fn message_contact_deadline_follows_its_wait() {
    let deadline = |args: serde_json::Value| forward_deadline("message_contact", &args).unwrap();
    let s = std::time::Duration::from_secs;
    assert_eq!(deadline(serde_json::json!({})), s(310));
    assert_eq!(deadline(serde_json::json!({"timeoutSecs": 60})), s(70));
    assert_eq!(deadline(serde_json::json!({"timeoutSecs": 0})), s(11));
    assert_eq!(
        deadline(serde_json::json!({"timeoutSecs": 99_999})),
        s(1810)
    );
    assert_eq!(
        deadline(serde_json::json!({"timeoutSecs": 60, "waitReply": false})),
        s(10)
    );
    assert_eq!(
        deadline(serde_json::json!({"timeoutSecs": 60, "waitReply": true})),
        s(70)
    );
}

fn extensions_with_query(query: &str) -> Extensions {
    let (parts, _) = http::Request::builder()
        .uri(format!("http://localhost/mcp?{query}"))
        .body(())
        .unwrap()
        .into_parts();
    let mut extensions = Extensions::new();
    extensions.insert(parts);
    extensions
}

#[test]
fn invocation_carries_raw_args_and_caller_identity() {
    let mut arguments = rmcp::model::JsonObject::new();
    arguments.insert("bot".into(), serde_json::json!("Alice"));
    let extensions = extensions_with_query("token=t&launchId=L-1&acpChatId=bot-b%2D7");
    let call = UiToolInvocation::from_parts("get_bot", Some(&arguments), &extensions)
        .into_call(McpSurface::Full);
    assert_eq!(
        call,
        UiToolCall {
            tool: "get_bot".into(),
            surface: McpSurface::Full,
            args: serde_json::json!({"bot": "Alice"}),
            caller_launch_id: Some("L-1".into()),
            caller_bot_id: Some("b-7".into()),
        }
    );

    let bare = UiToolInvocation::from_parts("browser_list_tabs", None, &Extensions::new())
        .into_call(McpSurface::Core);
    assert_eq!(bare.args, serde_json::json!({}));
    assert_eq!(bare.caller_launch_id, None);
    assert_eq!(bare.caller_bot_id, None);
    // 非 Bot 的 acpChatId 不算调用方 Bot。
    let chat = extensions_with_query("acpChatId=chat-1");
    assert_eq!(caller_bot_from_extensions(&chat), None);
}

/// 不应答查询的 UI：记录发出的事件。
struct SilentUi {
    answers: bool,
    pending: ports::PendingQueryMap,
    emitted: AtomicUsize,
}

impl ports::OrchestratorUi for SilentUi {
    fn emit_json(&self, _event: &str, _payload: String) -> std::result::Result<(), String> {
        self.emitted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn emit_json_to(
        &self,
        _target: &str,
        _event: &str,
        _payload: String,
    ) -> std::result::Result<(), String> {
        self.emitted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn pending_queries(&self) -> &ports::PendingQueryMap {
        &self.pending
    }

    fn ccchan_say(&self, _text: String, _duration_ms: u64) -> std::result::Result<(), String> {
        Ok(())
    }

    fn answers_queries(&self) -> bool {
        self.answers
    }
}

fn query(timeout: std::time::Duration) -> ports::FrontendQuery<'static> {
    ports::FrontendQuery {
        event: "orchestrator-query-panes",
        target: None,
        request_id: "r-1".into(),
        timeout,
        on_emit_error: ports::OnEmitError::KeepWaiting,
    }
}

#[tokio::test(start_paused = true)]
async fn query_frontend_fails_fast_when_the_ui_does_not_answer_queries() {
    let silent = SilentUi {
        answers: false,
        pending: Default::default(),
        emitted: AtomicUsize::new(0),
    };
    let ui: &dyn ports::OrchestratorUi = &silent;
    let started = tokio::time::Instant::now();
    let error = ui
        .query_frontend(
            query(std::time::Duration::from_secs(5)),
            &serde_json::json!({}),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, ports::FrontendQueryError::Emit(_)),
        "{error:?}"
    );
    assert_eq!(started.elapsed(), std::time::Duration::ZERO, "no waiting");
    assert_eq!(silent.emitted.load(Ordering::SeqCst), 0, "nothing emitted");
    assert!(silent.pending.lock().unwrap().is_empty());

    // 默认（应答查询）的 UI 照旧发事件、等到超时。
    let answering = SilentUi {
        answers: true,
        pending: Default::default(),
        emitted: AtomicUsize::new(0),
    };
    let ui: &dyn ports::OrchestratorUi = &answering;
    let started = tokio::time::Instant::now();
    let error = ui
        .query_frontend(
            query(std::time::Duration::from_secs(5)),
            &serde_json::json!({}),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, ports::FrontendQueryError::Timeout),
        "{error:?}"
    );
    assert_eq!(started.elapsed(), std::time::Duration::from_secs(5));
    assert_eq!(answering.emitted.load(Ordering::SeqCst), 1);
}

/// 记录被问了几次的策略；`passthrough` 决定它是否自称 passthrough。
struct CountingPolicy {
    passthrough: bool,
    asked: AtomicUsize,
}

impl HostSurfacePolicy for CountingPolicy {
    fn for_tool(&self, _name: &str) -> ToolDisposition {
        self.asked.fetch_add(1, Ordering::SeqCst);
        ToolDisposition::Local
    }

    fn for_route(&self, _method: &Method, _path: &str) -> RouteDisposition {
        self.asked.fetch_add(1, Ordering::SeqCst);
        RouteDisposition::Local
    }

    fn is_passthrough(&self) -> bool {
        self.passthrough
    }
}

/// 自称 passthrough、实则计数的进门。
struct PassthroughCountingAdmission(CountingAdmission);

impl Admission for PassthroughCountingAdmission {
    fn enter(&self, kind: AdmissionKind) -> Option<AdmissionGuard> {
        self.0.enter(kind)
    }

    fn is_passthrough(&self) -> bool {
        true
    }
}

/// 快路径只在两个端口都是 passthrough 时走：此时不问策略、不进门；否则两步照常。
#[test]
fn host_surface_fast_path_only_when_both_ports_pass_through() {
    assert!(HostSurface::desktop().is_passthrough());

    let policy = Arc::new(CountingPolicy {
        passthrough: true,
        asked: AtomicUsize::new(0),
    });
    let admission = Arc::new(PassthroughCountingAdmission(CountingAdmission::new(true)));
    let fast = HostSurface::new(policy.clone(), admission.clone());
    assert!(fast.is_passthrough());
    assert!(matches!(
        fast.tool_preflight("dispatch_task"),
        ToolPreflight::Proceed { forward: false, .. }
    ));
    assert_eq!(policy.asked.load(Ordering::SeqCst), 0);
    assert!(admission.0.entered().is_empty());

    // 进门不是 passthrough：照常问策略、进门。
    let slow = HostSurface::new(policy.clone(), Arc::new(CountingAdmission::new(true)));
    assert!(!slow.is_passthrough());
    slow.tool_preflight("dispatch_task");
    assert_eq!(policy.asked.load(Ordering::SeqCst), 1);

    // 策略不是 passthrough：同上。
    let policy = Arc::new(CountingPolicy {
        passthrough: false,
        asked: AtomicUsize::new(0),
    });
    let slow = HostSurface::new(policy.clone(), Arc::new(AlwaysAdmit));
    assert!(!slow.is_passthrough());
    slow.tool_preflight("dispatch_task");
    assert_eq!(policy.asked.load(Ordering::SeqCst), 1);
    assert!(!FixedPolicy(ToolDisposition::Local, RouteDisposition::Local).is_passthrough());
    assert!(!CountingAdmission::new(true).is_passthrough());
}

/// `is_desktop_owned`（`match`）与 [`DESKTOP_OWNED_TOOLS`] 在全量目录与集合上逐一一致。
#[test]
fn is_desktop_owned_matches_the_set() {
    let catalog = McpToolHandler::router_for_surface(McpSurface::Full);
    let mut checked = 0;
    for tool in catalog.list_all() {
        let name = tool.name.as_ref();
        assert_eq!(
            is_desktop_owned(name),
            DESKTOP_OWNED_TOOLS.contains(&name),
            "{name}"
        );
        checked += usize::from(is_desktop_owned(name));
    }
    assert_eq!(checked, DESKTOP_OWNED_TOOLS.len());
    assert!(!is_desktop_owned("not_a_tool"));
}

// ============ S8b-3a：执行转发来的调用 ============

/// 集合检查与工具面检查：D 以外一律 `NOT_FORWARDABLE`；core 面上不存在的 D 工具
/// `NOT_ON_SURFACE`，同一个工具在 full 面上放行。
#[test]
fn forwarded_calls_are_checked_against_the_set_and_the_surface() {
    for tool in DESKTOP_OWNED_TOOLS {
        assert_eq!(
            check_forwarded_call(tool, McpSurface::Full),
            Ok(()),
            "{tool}"
        );
        let on_core = check_forwarded_call(tool, McpSurface::Core);
        if CORE_MCP_TOOLS.contains(&tool) {
            assert_eq!(on_core, Ok(()), "{tool}");
        } else {
            assert!(on_core.unwrap_err().starts_with("NOT_ON_SURFACE"), "{tool}");
        }
    }
    let catalog = McpToolHandler::router_for_surface(McpSurface::Full);
    let mut refused = 0;
    for tool in catalog.list_all() {
        let name = tool.name.to_string();
        if is_desktop_owned(&name) {
            continue;
        }
        refused += 1;
        for surface in [McpSurface::Core, McpSurface::Full] {
            let error = check_forwarded_call(&name, surface).unwrap_err();
            assert!(error.starts_with("NOT_FORWARDABLE"), "{name}: {error}");
        }
    }
    assert_eq!(
        refused,
        catalog.list_all().len() - DESKTOP_OWNED_TOOLS.len()
    );
    assert!(check_forwarded_call("no_such_tool", McpSurface::Full).is_err());
}

/// 函数体在 crate 的 24 个：与 `DESKTOP_HOSTED_TOOLS` 不相交，并集恰好是 D。
#[test]
fn crate_bodied_and_desktop_hosted_partition_the_desktop_owned_set() {
    for tool in CRATE_BODIED_DESKTOP_TOOLS {
        assert!(is_desktop_owned(tool), "{tool} ∉ D");
        assert!(
            !DESKTOP_HOSTED_TOOLS.contains(&tool),
            "{tool} has two bodies"
        );
    }
    assert_eq!(
        CRATE_BODIED_DESKTOP_TOOLS.len() + DESKTOP_HOSTED_TOOLS.len(),
        DESKTOP_OWNED_TOOLS.len()
    );
}

/// 参数错的正文与 rmcp 的 `Parameters` 提取失败时同一个前缀。
#[test]
fn forwarded_params_errors_use_the_rmcp_wording() {
    #[derive(Debug, serde::Deserialize)]
    struct Needs {
        #[allow(dead_code)]
        text: String,
    }
    let error = forwarded_params::<Needs>(serde_json::json!({})).unwrap_err();
    assert!(error.starts_with(INVALID_PARAMS_PREFIX), "{error}");
    assert_eq!(INVALID_PARAMS_PREFIX, "failed to deserialize parameters: ");
}
