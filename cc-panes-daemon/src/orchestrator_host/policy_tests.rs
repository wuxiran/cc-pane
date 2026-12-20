//! 策略表的覆盖面（docs/123 §8.4.2 第 5 条 `daemon_policy_covers_every_tool_and_route`）。
use std::collections::BTreeSet;
use std::path::Path;

use cc_panes_orchestrator::service::host_surface::{
    Admission, AdmissionKind, HostSurfacePolicy, RouteDisposition, ToolDisposition, Unavailable,
    DESKTOP_OWNED_TOOLS,
};

use super::*;

fn golden() -> serde_json::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../cc-panes-orchestrator/testdata/mcp_tool_catalog.golden.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("read golden")).expect("golden json")
}

fn golden_names(surface: &str) -> BTreeSet<String> {
    golden()[surface]
        .as_array()
        .expect("surface")
        .iter()
        .map(|tool| tool["name"].as_str().expect("name").to_string())
        .collect()
}

/// 每个工具恰好在一张表里，四张表合起来恰好是 golden 的全量面。
#[test]
fn daemon_policy_covers_every_tool_and_route() {
    let full = golden_names("full");
    assert_eq!(full.len(), 135);
    let mut seen = BTreeSet::new();
    let tables: [(&str, &[&str]); 4] = [
        ("read", &S8B1_READ_TOOLS),
        ("s8b-2", &S8B2_TOOLS),
        ("launch", &LAUNCH_FAMILY_TOOLS),
        ("desktop-owned", &DESKTOP_OWNED_TOOLS),
    ];
    for (table, names) in tables {
        for name in names {
            assert!(
                seen.insert(*name),
                "{name} is in more than one table ({table})"
            );
            assert!(
                full.contains(*name),
                "{name} ({table}) is not in the golden catalog"
            );
        }
    }
    assert_eq!(seen.len(), full.len(), "every golden tool is classified");

    let policy = DaemonSurfacePolicy::default();
    for name in &full {
        let expected = if DESKTOP_OWNED_TOOLS.contains(&name.as_str()) {
            ToolDisposition::ForwardToDesktop
        } else {
            ToolDisposition::Local
        };
        assert_eq!(policy.for_tool(name), expected, "{name}");
    }
    // 规格 §8.4.2：(c2) 恰好这 9 个；只读 43 个里只有 `check_ssh_machine` 推迟到 S8b-2。
    assert_eq!(
        LAUNCH_FAMILY_TOOLS.iter().copied().collect::<BTreeSet<_>>(),
        [
            "approve_stage",
            "create_workflow",
            "create_worktree",
            "cursor_bridge",
            "dispatch_task",
            "launch_task",
            "open_terminal_tab",
            "retry_task",
            "start_runner",
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(S8B1_READ_TOOLS.len() + 1 + GITHUB_READ_TOOLS.len(), 43);
    assert!(S8B2_TOOLS.contains(&"check_ssh_machine"));
    for tool in GITHUB_READ_TOOLS {
        assert!(
            S8B2_TOOLS.contains(&tool) && !S8B1_READ_TOOLS.contains(&tool),
            "{tool}: a term-scoped runner handles GitHub reads"
        );
        assert_eq!(policy.for_tool(tool), ToolDisposition::Local, "{tool}");
    }
    assert!(
        S8B2_TOOLS.contains(&"message_tab"),
        "U4: message_tab runs in the daemon, with the writes (S8b-2)"
    );
    assert_eq!(
        policy.for_tool("a_tool_nobody_classified"),
        ToolDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED))
    );

    for name in [
        "set_cli_launcher_override",
        "clear_cli_launcher_override",
        "import_shared_mcp_from_claude",
    ] {
        assert_eq!(
            policy.for_tool(name),
            ToolDisposition::ForwardToDesktop,
            "{name} requires the writable desktop settings"
        );
    }
    // REST：编排端口上的 25 条路由与 8 个挂载点（与 src-tauri `EXPECTED_REST_ROUTES` /
    // `EXPECTED_NESTED_PREFIXES` + MCP 挂载 + `/mcp-hub` 同一份清单），每条都有分类。
    let routes = [
        "/api/launch-task",
        "/api/internal/orchestration-write",
        "/api/workflow-approvals",
        "/api/workflow-approvals/approve",
        "/api/retry-dispatched-task",
        "/api/projects",
        "/api/task-status/{task_id}",
        "/api/sessions",
        "/api/session-status/{session_id}",
        "/api/write-to-session",
        "/api/submit-to-session",
        "/api/kill-session",
        "/api/terminal/session-started",
        "/api/terminal/session-identity-cleared",
        "/api/notifications/trigger",
        "/api/ccchan/say",
        "/api/hook-event",
        "/api/task-queue/permission-request",
        "/api/task-queue/permission-request/wait",
        "/api/memory/recall",
        "/api/plan/tag",
        "/api/plan/recent",
        "/api/plan/search",
        "/api/plan/archive",
        "/api/health",
    ];
    let mounts = [
        "/api/heavy-jobs",
        "/acp",
        "/mesh",
        "/automations",
        "/provider-export",
        "/mcp-hub",
        "/mcp",
        "/mcp-full",
    ];
    let classified: BTreeSet<&str> = LOCAL_ROUTES.iter().chain(MOUNTS.iter()).copied().collect();
    let expected: BTreeSet<&str> = routes.iter().chain(mounts.iter()).copied().collect();
    assert_eq!(classified, expected);
    assert_eq!(
        LOCAL_ROUTES.len() + MOUNTS.len(),
        expected.len(),
        "no route is classified twice"
    );
    for path in expected {
        let disposition = policy.for_route(&Method::GET, path);
        assert_eq!(disposition, RouteDisposition::Local, "{path}");
    }
    // 挂载点下的原始路径按前缀归类；前缀相同但不在挂载点下的不算（`/mcp-fullx`）。
    for (path, expected) in [
        ("/acp/anything", RouteDisposition::Local),
        ("/mesh/bots", RouteDisposition::Local),
        ("/automations/", RouteDisposition::Local),
        ("/provider-export/redeem", RouteDisposition::Local),
        ("/api/heavy-jobs/acquire", RouteDisposition::Local),
        ("/mcp-hub/x", RouteDisposition::Local),
        ("/mcp/", RouteDisposition::Local),
        ("/mcp-full/x", RouteDisposition::Local),
        (
            "/mcp-fullx",
            RouteDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED)),
        ),
        (
            "/api/sessions/extra",
            RouteDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED)),
        ),
    ] {
        assert_eq!(policy.for_route(&Method::GET, path), expected, "{path}");
    }
    assert_eq!(
        policy.for_route(&Method::GET, "/api/not-a-route"),
        RouteDisposition::Unavailable(Unavailable::not_yet(UNCLASSIFIED))
    );

    // 源码护栏：crate 的 build_router 里 `.route(` / `.nest_service(` 的个数与上面的清单一致，
    // 新增路由时这里失败，逼作者给出它在 daemon 上的类。
    let router = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../cc-panes-orchestrator/src/service/transport/router.rs"),
    )
    .expect("router source");
    let production = router
        .split("#[cfg(test)]")
        .next()
        .expect("production part");
    assert_eq!(production.matches(".route(").count(), routes.len());
    // 5 个桥 / 门禁 + `/mcp-hub` + MCP 挂载表循环里的一处。
    assert_eq!(production.matches(".nest_service(").count(), 7);
}

/// `Write` 进门计入排空、闸门关着就拒；`Exempt` 永远放行、不计数。
#[test]
fn gate_admission_counts_writes_and_lets_exempt_calls_through() {
    let gate = InflightGate::new();
    let admission = GateAdmission::new(gate.clone());
    assert!(
        admission.enter(AdmissionKind::Write).is_none(),
        "closed gate"
    );
    assert!(
        admission.enter(AdmissionKind::Exempt).is_some(),
        "exempt calls pass a closed gate"
    );
    gate.open();
    let write = admission.enter(AdmissionKind::Write).expect("open gate");
    let _exempt = admission.enter(AdmissionKind::Exempt).expect("exempt");
    assert_eq!(gate.inflight(), 1, "only the write is counted");
    drop(write);
    assert_eq!(gate.inflight(), 0, "dropping the guard leaves the gate");
}

/// Forwarded desktop calls: refused once the gate closes (no new side effect the
/// teardown could cancel mid-way) and counted in drain; the long reply wait is
/// refused once closed but not counted.
#[test]
fn gate_admission_refuses_and_counts_forwarded_calls() {
    let gate = InflightGate::new();
    let admission = GateAdmission::new(gate.clone());
    gate.open();
    let forwarded = admission
        .enter(AdmissionKind::Forwarded)
        .expect("open gate admits a forwarded call");
    let waiting = admission
        .enter(AdmissionKind::ForwardedWait)
        .expect("open gate admits a reply wait");
    assert_eq!(gate.inflight(), 1, "the forwarded call is drained");
    gate.close();
    assert!(admission.enter(AdmissionKind::Forwarded).is_none());
    assert!(admission.enter(AdmissionKind::ForwardedWait).is_none());
    drop(waiting);
    assert_eq!(gate.inflight(), 1);
    drop(forwarded);
    assert_eq!(gate.inflight(), 0);
}
