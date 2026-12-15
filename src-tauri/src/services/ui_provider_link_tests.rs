use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cc_panes_api::control::fixtures::DOWNLINKS;
use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, ControlUplink, HostRole, OrchestratorHostState,
    OrchestratorSnapshot, PendingLaunch, ToolSurface, UiAccept, UiCall, UiCancel, UiCancelReason,
    UiError, UiGo, UiProviderWelcome, WorkflowStamp,
};
use cc_panes_core::models::settings::OrchestratorSettings;
use futures_util::future::BoxFuture;
use serde_json::json;
use tokio::sync::mpsc;

use super::*;

/// 可编排的假分发：按工具名决定结果；`slow` 永不返回，drop 时置位。
#[derive(Default)]
struct FakeDispatcher {
    calls: AtomicUsize,
    slow_dropped: Arc<AtomicBool>,
}

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl UiToolDispatcher for FakeDispatcher {
    fn dispatch(&self, call: UiCall) -> BoxFuture<'static, UiDispatchOutcome> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let flag = DropFlag(self.slow_dropped.clone());
        Box::pin(async move {
            match call.tool.as_str() {
                "ok" => UiDispatchOutcome::Text(format!("ran {}", call.args["n"])),
                "fail" => UiDispatchOutcome::Failed(UiError::new("TAB_GONE", "tab closed")),
                "tool_error" => UiDispatchOutcome::ToolError("错误: 面板不存在".to_string()),
                "busy" => UiDispatchOutcome::NotReady("frontend not ready".to_string()),
                _ => {
                    let _flag = flag;
                    std::future::pending::<UiDispatchOutcome>().await
                }
            }
        })
    }
}

fn session_with(
    dispatcher: Arc<dyn UiToolDispatcher>,
) -> (UiProviderSession, mpsc::Receiver<String>) {
    let (tx, rx) = mpsc::channel(OUTBOUND_CAPACITY);
    (UiProviderSession::new(dispatcher, tx), rx)
}

/// 已被 daemon 接受、协商了执行握手的会话。
fn ready_session(
    dispatcher: Arc<dyn UiToolDispatcher>,
) -> (UiProviderSession, mpsc::Receiver<String>) {
    let (mut session, rx) = session_with(dispatcher);
    session.handle(handshake_welcome());
    (session, rx)
}

fn handshake_welcome() -> ControlDownlink {
    ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: true,
        primary: true,
        host: HostRole::Daemon,
        lease_epoch: None,
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
            capabilities::UI_TOOL_FORWARD_V1.to_string(),
        ],
        reason: None,
    })
}

fn go(call_id: &str, deadline_ms: u64) -> ControlDownlink {
    ControlDownlink::UiGo(UiGo {
        call_id: call_id.to_string(),
        deadline_ms,
    })
}

/// 走完握手：uiCall → 期待 uiAccept → uiGo。
async fn run(
    session: &mut UiProviderSession,
    rx: &mut mpsc::Receiver<String>,
    call_id: &str,
    tool: &str,
    deadline_ms: u64,
) {
    session.handle(call(call_id, tool, deadline_ms));
    assert_eq!(
        next_uplink(rx).await,
        ControlUplink::UiAccept(UiAccept {
            call_id: call_id.to_string(),
        })
    );
    session.handle(go(call_id, deadline_ms));
}

fn call(call_id: &str, tool: &str, deadline_ms: u64) -> ControlDownlink {
    ControlDownlink::UiCall(UiCall {
        call_id: call_id.to_string(),
        tool: tool.to_string(),
        surface: ToolSurface::Core,
        args: json!({ "n": 7 }),
        caller_launch_id: None,
        caller_bot_id: None,
        deadline_ms,
    })
}

async fn next_uplink(rx: &mut mpsc::Receiver<String>) -> ControlUplink {
    let text = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("uplink within 5s")
        .expect("outbound open");
    ControlUplink::parse(&text)
        .unwrap()
        .expect("protocol frame")
}

async fn assert_silent(rx: &mut mpsc::Receiver<String>) {
    let quiet = tokio::time::timeout(Duration::from_millis(80), rx.recv()).await;
    assert!(quiet.is_err(), "unexpected uplink: {quiet:?}");
}

#[test]
fn hello_is_gated_by_orchestrator_host_setting() {
    let default = OrchestratorSettings::default();
    assert_eq!(default.host, "desktop");
    assert!(
        !ui_provider_enabled_with_env(&default, None),
        "default keeps today's behaviour"
    );

    let auto = OrchestratorSettings {
        host: "auto".to_string(),
        ..Default::default()
    };
    assert!(ui_provider_enabled_with_env(&auto, None));
    assert!(ui_provider_enabled_with_env(&default, Some("auto")));
    assert!(!ui_provider_enabled_with_env(&auto, Some("desktop")));
    // 生产入口按进程环境解析，结果与纯函数一致。
    let env =
        std::env::var(cc_panes_core::models::orchestrator_settings::ORCHESTRATOR_HOST_ENV).ok();
    assert_eq!(
        ui_provider_enabled(&auto),
        ui_provider_enabled_with_env(&auto, env.as_deref())
    );
}

#[test]
fn hello_declares_only_implemented_capabilities() {
    let hello = hello("app-1");
    assert_eq!(hello.protocol, 1);
    assert_eq!(hello.orchestrator_protocol, 1);
    assert_eq!(hello.instance_id, "app-1");
    assert!(hello.has_capability(capabilities::UI_PROVIDER_V1));
    assert!(hello.has_capability(capabilities::ORCHESTRATOR_EVENT_V1));
    assert!(hello.has_capability(capabilities::UI_CALL_HANDSHAKE_V1));
    assert!(hello.has_capability(capabilities::HOST_COORDINATION_V1));
    assert!(hello.has_capability(capabilities::UI_TOOL_FORWARD_V1));
    assert!(
        !hello.has_capability(capabilities::WORKFLOW_LEASE_V1),
        "lease semantics are not implemented on the desktop yet"
    );
    let wire = ControlUplink::UiProviderHello(hello).to_json();
    let parsed: serde_json::Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(parsed["type"], "uiProviderHello");
    assert_eq!(parsed["instanceId"], "app-1");
}

#[test]
fn launch_ack_message_matches_the_protocol() {
    assert_eq!(
        ControlUplink::parse(&launch_ack_message("s1", Some("t1"))).unwrap(),
        Some(ControlUplink::LaunchAck(cc_panes_api::control::LaunchAck {
            session_id: "s1".to_string(),
            tab_id: Some("t1".to_string()),
        }))
    );
}

#[test]
fn event_names_match_the_orchestrator_contract() {
    assert_eq!(
        LAUNCH_TASK_EVENT,
        crate::services::orchestrator_service::ports::events::LAUNCH_TASK
    );
    assert_eq!(WORKFLOW_CHANGED_EVENT, "workflow-changed");
}

#[tokio::test]
async fn every_downlink_golden_is_understood_by_the_session() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, _rx) = session_with(dispatcher.clone());
    for golden in DOWNLINKS {
        let message = ControlDownlink::parse(golden.json)
            .unwrap_or_else(|e| panic!("{}: {e}", golden.file))
            .unwrap_or_else(|| panic!("{} not recognised", golden.file));
        let actions = session.handle(message.clone());
        match message {
            ControlDownlink::UiProviderWelcome(_) => {
                assert!(matches!(
                    actions.as_slice(),
                    [ProviderAction::PullSnapshot(_)]
                ));
            }
            ControlDownlink::OrchestratorEvent(event) => assert_eq!(
                actions,
                vec![ProviderAction::Emit {
                    event: event.event,
                    payload: event.payload,
                }]
            ),
            ControlDownlink::UiCall(_)
            | ControlDownlink::UiGo(_)
            | ControlDownlink::UiCancel(_) => {
                assert!(actions.is_empty())
            }
        }
    }
    // 金样 welcome 是 S7 形状（没有 `ui_tool_forward_v1`）：uiGo 金样放行了 uiCall 金样，
    // 但照 S7 回 uiBusy，不交给真实分发（S8b-3a 的门控）。
    assert_eq!(
        dispatcher.calls.load(Ordering::SeqCst),
        0,
        "an S7-shaped welcome never reaches the real dispatcher"
    );
    // 金样里的 uiCancel 撤掉了 uiCall 金样那次调用（同一个 callId）。
    assert_eq!(session.in_flight_count(), 0);
}

#[tokio::test]
async fn successful_call_returns_the_tool_text_verbatim() {
    let (mut session, mut rx) = ready_session(Arc::new(FakeDispatcher::default()));
    run(&mut session, &mut rx, "c1", "ok", 5_000).await;
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::ok("c1", "ran 7"))
    );
    assert_eq!(session.in_flight_count(), 0);
}

#[tokio::test]
async fn failing_tool_returns_its_error() {
    let (mut session, mut rx) = ready_session(Arc::new(FakeDispatcher::default()));
    run(&mut session, &mut rx, "c2", "fail", 5_000).await;
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::err("c2", UiError::new("TAB_GONE", "tab closed")))
    );
}

/// S8b-3a：工具执行了、回了 `isError`：正文原样带回，`uiResult.isError = true`。
#[tokio::test]
async fn tool_error_is_returned_verbatim_with_the_is_error_flag() {
    let (mut session, mut rx) = ready_session(Arc::new(FakeDispatcher::default()));
    run(&mut session, &mut rx, "c2e", "tool_error", 5_000).await;
    let ControlUplink::UiResult(result) = next_uplink(&mut rx).await else {
        panic!("tool error must answer uiResult");
    };
    assert_eq!(result, UiResult::tool_error("c2e", "错误: 面板不存在"));
    assert!(result.is_error);
}

#[tokio::test]
async fn an_early_connection_picks_up_the_dispatcher_without_reconnecting() {
    let slot = Arc::new(UiToolDispatcherSlot::default());
    let (tx, mut rx) = mpsc::channel(OUTBOUND_CAPACITY);
    let mut session = slot.session(tx);
    session.handle(handshake_welcome());
    run(&mut session, &mut rx, "early", "ok", 5_000).await;
    assert!(matches!(
        next_uplink(&mut rx).await,
        ControlUplink::UiBusy(_)
    ));

    // 接单时还没装，放行前装好。同一连接不必再次 hello。
    session.handle(call("pending", "ok", 5_000));
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiAccept(UiAccept {
            call_id: "pending".to_string()
        })
    );
    let dispatcher = Arc::new(FakeDispatcher::default());
    slot.install(dispatcher.clone());
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    session.handle(go("pending", 5_000));
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::ok("pending", "ran 7"))
    );
    drop(session);

    let (tx, mut rx) = mpsc::channel(OUTBOUND_CAPACITY);
    let mut reconnected = slot.session(tx);
    reconnected.handle(handshake_welcome());
    run(&mut reconnected, &mut rx, "new", "ok", 5_000).await;
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::ok("new", "ran 7"))
    );
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);
}

/// S8b-3a 的门控：welcome 声明了握手、但没声明 `ui_tool_forward_v1`（S7 的 daemon）时，
/// 放行之后也不交给真实分发，照 S7 回 `uiBusy`；握手本身照旧。
#[tokio::test]
async fn real_dispatch_requires_the_forward_capability_in_the_welcome() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = session_with(dispatcher.clone());
    session.handle(ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: true,
        primary: true,
        host: HostRole::Daemon,
        lease_epoch: None,
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
        ],
        reason: None,
    }));
    run(&mut session, &mut rx, "s7", "ok", 5_000).await;
    let ControlUplink::UiBusy(busy) = next_uplink(&mut rx).await else {
        panic!("an S7 daemon gets uiBusy after uiGo");
    };
    assert_eq!(busy.call_id, "s7");
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);

    // 同一个会话收到声明了它的 welcome（重新 hello 之后）：交给真实分发。
    session.handle(handshake_welcome());
    run(&mut session, &mut rx, "s8", "ok", 5_000).await;
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::ok("s8", "ran 7"))
    );
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn not_ready_answers_ui_busy() {
    let (mut session, mut rx) = ready_session(Arc::new(FakeDispatcher::default()));
    run(&mut session, &mut rx, "c3", "busy", 5_000).await;
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiBusy(cc_panes_api::control::UiBusy {
            call_id: "c3".to_string(),
            reason: Some("frontend not ready".to_string()),
        })
    );
}

#[tokio::test]
async fn unwired_dispatcher_answers_busy_not_success() {
    let (mut session, mut rx) = ready_session(Arc::new(UnwiredUiToolDispatcher));
    run(&mut session, &mut rx, "c4", "list_panes", 5_000).await;
    let ControlUplink::UiBusy(busy) = next_uplink(&mut rx).await else {
        panic!("unwired dispatch must answer uiBusy");
    };
    assert_eq!(busy.call_id, "c4");
    assert!(busy.reason.unwrap().contains("list_panes"));
}

#[tokio::test]
async fn desktop_deadline_gives_up_with_ui_call_timeout() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    run(&mut session, &mut rx, "c5", "slow", 30).await;
    let ControlUplink::UiResult(result) = next_uplink(&mut rx).await else {
        panic!("timeout must answer uiResult");
    };
    assert_eq!(result.call_id, "c5");
    assert!(!result.ok);
    // 已经开始执行：到期放弃是「可能已执行」，不是「没执行」。
    let error = result.error.unwrap();
    assert_eq!(error.code, codes::UI_CALL_EXECUTION_TIMEOUT);
    assert!(!error.never_executed());
    assert_eq!(session.in_flight_count(), 0);
    assert!(
        dispatcher.slow_dropped.load(Ordering::SeqCst),
        "work is abandoned"
    );
}

#[tokio::test]
async fn cancel_aborts_the_call_and_suppresses_its_result() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    run(&mut session, &mut rx, "c6", "slow", 60_000).await;
    assert_eq!(session.in_flight_count(), 1);
    session.handle(ControlDownlink::UiCancel(UiCancel {
        call_id: "c6".to_string(),
        reason: UiCancelReason::ClientCancelled,
    }));
    assert_eq!(session.in_flight_count(), 0);
    assert_silent(&mut rx).await;
    assert!(
        dispatcher.slow_dropped.load(Ordering::SeqCst),
        "dispatch future dropped"
    );
    // 取消一个不存在的调用是无害的。
    assert!(!session.cancel("c6"));
}

#[tokio::test]
async fn duplicate_call_ids_are_dispatched_once() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    run(&mut session, &mut rx, "c7", "slow", 60_000).await;
    session.handle(call("c7", "slow", 60_000));
    session.handle(go("c7", 60_000));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    assert_silent(&mut rx).await;
    assert_eq!(session.in_flight_count(), 1);
}

/// review 建议项 3：已完成的调用被重复投递（比如 daemon 重发）不能再执行一次。
#[tokio::test]
async fn duplicate_arriving_after_completion_is_not_executed_again() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    run(&mut session, &mut rx, "c20", "ok", 5_000).await;
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(cc_panes_api::control::UiResult::ok("c20", "ran 7"))
    );
    assert_eq!(session.in_flight_count(), 0);
    session.handle(call("c20", "ok", 5_000));
    session.handle(go("c20", 5_000));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    assert_silent(&mut rx).await;
}

/// 取消先于调用到达：迟到的调用不执行。
#[tokio::test]
async fn call_arriving_after_its_cancel_is_not_executed() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    session.handle(ControlDownlink::UiCancel(UiCancel {
        call_id: "c21".to_string(),
        reason: UiCancelReason::Timeout,
    }));
    session.handle(call("c21", "ok", 5_000));
    session.handle(go("c21", 5_000));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    assert_silent(&mut rx).await;
}

/// 历史有界：超过 [`FINISHED_CALL_HISTORY`] 之后最老的 id 被淘汰。
#[test]
fn finished_call_history_is_bounded() {
    let mut table = CallTable::default();
    for i in 0..=FINISHED_CALL_HISTORY {
        table.finish(&format!("c{i}"));
    }
    assert_eq!(table.finished.len(), FINISHED_CALL_HISTORY);
    assert_eq!(table.finished_order.len(), FINISHED_CALL_HISTORY);
    assert!(!table.seen("c0"), "oldest id evicted");
    assert!(table.seen("c1") && table.seen(&format!("c{FINISHED_CALL_HISTORY}")));
}

#[tokio::test]
async fn dropping_the_session_aborts_in_flight_calls() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    run(&mut session, &mut rx, "c8", "slow", 60_000).await;
    drop(session);
    tokio::task::yield_now().await;
    for _ in 0..50 {
        if dispatcher.slow_dropped.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(dispatcher.slow_dropped.load(Ordering::SeqCst));
    assert!(rx.recv().await.is_none(), "no result after disconnect");
}

#[tokio::test]
async fn rejected_welcome_does_not_pull_a_snapshot() {
    let (mut session, _rx) = session_with(Arc::new(FakeDispatcher::default()));
    let actions = session.handle(ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: false,
        primary: false,
        host: HostRole::Vacant,
        lease_epoch: None,
        capabilities: Vec::new(),
        reason: Some("missing capability".to_string()),
    }));
    assert!(actions.is_empty());
    assert!(!session.welcome().unwrap().accepted);
}

fn snapshot() -> OrchestratorSnapshot {
    OrchestratorSnapshot {
        protocol: 1,
        host: OrchestratorHostState::vacant(),
        workflows: vec![
            WorkflowStamp {
                id: "wf-1".to_string(),
                updated_at: "t1".to_string(),
            },
            WorkflowStamp {
                id: "wf-2".to_string(),
                updated_at: "t2".to_string(),
            },
        ],
        pending_launches: vec![PendingLaunch {
            session_id: "sess-1".to_string(),
            payload: json!({ "sessionId": "sess-1", "taskId": "task-1", "title": null }),
        }],
        pending_notifications: Vec::new(),
    }
}

/// review 建议项 7 / 6：一份快照恰好一次整表对齐；补播的启动带 `replayed`。
#[test]
fn snapshot_reconciles_workflows_once_and_marks_replayed_launches() {
    assert_eq!(
        snapshot_actions(&snapshot()),
        vec![
            ProviderAction::Emit {
                event: "workflow-changed".to_string(),
                payload: json!({ "id": null, "source": "snapshot", "workflowIds": ["wf-1", "wf-2"] }),
            },
            ProviderAction::Emit {
                event: "orchestrator-launch-task".to_string(),
                payload: json!({
                    "sessionId": "sess-1",
                    "taskId": "task-1",
                    "title": null,
                    "replayed": true,
                }),
            },
        ]
    );
}

/// 空快照也要对齐一次：断线期间工作流全被删掉时，前端得把它们清掉。
#[test]
fn empty_snapshot_still_reconciles_the_workflow_table() {
    let empty = OrchestratorSnapshot {
        workflows: Vec::new(),
        pending_launches: Vec::new(),
        ..snapshot()
    };
    assert_eq!(
        snapshot_actions(&empty),
        vec![ProviderAction::Emit {
            event: "workflow-changed".to_string(),
            payload: json!({ "id": null, "source": "snapshot", "workflowIds": [] }),
        }]
    );
}

fn accepted_welcome() -> ControlDownlink {
    ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: true,
        primary: true,
        host: HostRole::Daemon,
        lease_epoch: None,
        capabilities: Vec::new(),
        reason: None,
    })
}

fn pull_ticket(session: &mut UiProviderSession) -> SnapshotTicket {
    match session.handle(accepted_welcome()).as_slice() {
        [ProviderAction::PullSnapshot(ticket)] => ticket.clone(),
        other => panic!("expected one PullSnapshot, got {other:?}"),
    }
}

/// review 建议项 5：两次拉快照倒序完成时，旧的那份不能覆盖新的。
#[tokio::test]
async fn snapshot_responses_completing_out_of_order_apply_only_the_newest() {
    let (mut session, _rx) = session_with(Arc::new(FakeDispatcher::default()));
    let older = pull_ticket(&mut session);
    let newer = pull_ticket(&mut session);
    let mut applied = Vec::new();
    assert!(newer.apply_if_current(|| applied.push("newer")));
    assert!(!older.apply_if_current(|| applied.push("older")));
    assert_eq!(applied, vec!["newer"]);
}

/// 连接断了（会话 drop）之后才回来的快照属于旧连接，不补播。
#[tokio::test]
async fn snapshot_arriving_after_disconnect_is_dropped() {
    let (mut session, _rx) = session_with(Arc::new(FakeDispatcher::default()));
    let ticket = pull_ticket(&mut session);
    drop(session);
    assert!(!ticket.apply_if_current(|| panic!("stale snapshot applied")));
}

/// review 建议项 8：只转发 §4.4 列出的事件名。
#[tokio::test]
async fn orchestrator_events_outside_the_allowlist_are_dropped() {
    let (mut session, _rx) = session_with(Arc::new(FakeDispatcher::default()));
    for name in FORWARDED_EVENTS {
        let actions = session.handle(ControlDownlink::OrchestratorEvent(
            cc_panes_api::control::OrchestratorEvent {
                event: name.to_string(),
                payload: json!({}),
            },
        ));
        assert_eq!(actions.len(), 1, "{name} must be forwarded");
    }
    for name in [
        "orchestrator-confirm-gh-merge",
        "orchestrator-query-panes",
        "tauri://close-requested",
        "",
    ] {
        let actions = session.handle(ControlDownlink::OrchestratorEvent(
            cc_panes_api::control::OrchestratorEvent {
                event: name.to_string(),
                payload: json!({ "requestId": "r1" }),
            },
        ));
        assert!(actions.is_empty(), "{name:?} must be dropped");
    }
}

#[test]
fn forwarded_event_names_match_their_owners() {
    assert!(FORWARDED_EVENTS
        .contains(&crate::services::orchestrator_service::ports::events::HISTORY_UPDATED));
    assert!(FORWARDED_EVENTS
        .contains(&crate::services::orchestrator_service::ports::events::PLAN_RECORDED));
    assert!(FORWARDED_EVENTS.contains(&cc_panes_core::events::ORCHESTRATION_PIPE_EVENT));
}

#[tokio::test]
async fn reconnect_starts_a_fresh_session_that_pulls_the_snapshot_again() {
    let dispatcher: Arc<dyn UiToolDispatcher> = Arc::new(FakeDispatcher::default());
    let welcome = ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: true,
        primary: true,
        host: HostRole::Daemon,
        lease_epoch: Some(4),
        capabilities: vec![
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
            capabilities::UI_TOOL_FORWARD_V1.to_string(),
        ],
        reason: None,
    });

    // 第一条连接：在途调用随断线中止。
    let (mut first, mut first_rx) = session_with(dispatcher.clone());
    assert!(matches!(
        first.handle(welcome.clone()).as_slice(),
        [ProviderAction::PullSnapshot(_)]
    ));
    run(&mut first, &mut first_rx, "c9", "slow", 60_000).await;
    drop(first);
    assert!(first_rx.recv().await.is_none());

    // 重连：新会话、重新 welcome、再拉一次快照，补播断线期间的启动。
    let (mut second, mut second_rx) = session_with(dispatcher);
    assert!(second.welcome().is_none());
    assert!(matches!(
        second.handle(welcome).as_slice(),
        [ProviderAction::PullSnapshot(_)]
    ));
    assert_eq!(second.welcome().unwrap().lease_epoch, Some(4));
    assert_eq!(snapshot_actions(&snapshot()).len(), 2);
    run(&mut second, &mut second_rx, "c10", "ok", 5_000).await;
    assert_eq!(
        next_uplink(&mut second_rx).await,
        ControlUplink::UiResult(UiResult::ok("c10", "ran 7"))
    );
}

#[path = "ui_provider_link_handshake_tests.rs"]
mod handshake;

#[tokio::test]
async fn host_events_require_an_accepted_welcome_and_are_not_webview_events() {
    use cc_panes_orchestrator::notification::{HOOK_OBSERVED, HOST_NOTICE};
    let (mut session, _rx) = session_with(Arc::new(FakeDispatcher::default()));
    let event = |name: &str| {
        ControlDownlink::OrchestratorEvent(cc_panes_api::control::OrchestratorEvent {
            event: name.into(),
            payload: json!({"sessionId":"s"}),
        })
    };
    assert!(session.handle(event(HOOK_OBSERVED)).is_empty());
    assert!(session.handle(event(HOST_NOTICE)).is_empty());
    session.handle(handshake_welcome());
    assert!(matches!(
        session.handle(event(HOOK_OBSERVED)).as_slice(),
        [ProviderAction::Hook(_)]
    ));
    assert!(matches!(
        session.handle(event(HOST_NOTICE)).as_slice(),
        [ProviderAction::Notice(_)]
    ));
}
