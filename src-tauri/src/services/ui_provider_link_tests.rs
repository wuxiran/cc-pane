use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cc_panes_api::control::fixtures::DOWNLINKS;
use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, ControlUplink, HostRole, OrchestratorHostState,
    OrchestratorSnapshot, PendingLaunch, ToolSurface, UiCall, UiCancel, UiCancelReason, UiError,
    UiProviderWelcome, WorkflowStamp,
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

fn call(call_id: &str, tool: &str, deadline_ms: u64) -> ControlDownlink {
    ControlDownlink::UiCall(UiCall {
        call_id: call_id.to_string(),
        tool: tool.to_string(),
        surface: ToolSurface::Core,
        args: json!({ "n": 7 }),
        caller_launch_id: None,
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
        !ui_provider_enabled(&default),
        "default keeps today's behaviour"
    );

    let auto = OrchestratorSettings {
        host: "auto".to_string(),
        ..Default::default()
    };
    assert!(ui_provider_enabled(&auto));
}

#[test]
fn hello_declares_only_implemented_capabilities() {
    let hello = hello("app-1");
    assert_eq!(hello.protocol, 1);
    assert_eq!(hello.orchestrator_protocol, 1);
    assert_eq!(hello.instance_id, "app-1");
    assert!(hello.has_capability(capabilities::UI_PROVIDER_V1));
    assert!(hello.has_capability(capabilities::ORCHESTRATOR_EVENT_V1));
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
                assert_eq!(actions, vec![ProviderAction::PullSnapshot]);
            }
            ControlDownlink::OrchestratorEvent(event) => assert_eq!(
                actions,
                vec![ProviderAction::Emit {
                    event: event.event,
                    payload: event.payload,
                }]
            ),
            ControlDownlink::UiCall(_) | ControlDownlink::UiCancel(_) => {
                assert!(actions.is_empty())
            }
        }
    }
    assert_eq!(
        dispatcher.calls.load(Ordering::SeqCst),
        1,
        "the uiCall golden was dispatched"
    );
    // 金样里的 uiCancel 撤掉了 uiCall 金样那次调用（同一个 callId）。
    assert_eq!(session.in_flight_count(), 0);
}

#[tokio::test]
async fn successful_call_returns_the_tool_text_verbatim() {
    let (mut session, mut rx) = session_with(Arc::new(FakeDispatcher::default()));
    session.handle(call("c1", "ok", 5_000));
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::ok("c1", "ran 7"))
    );
    assert_eq!(session.in_flight_count(), 0);
}

#[tokio::test]
async fn failing_tool_returns_its_error() {
    let (mut session, mut rx) = session_with(Arc::new(FakeDispatcher::default()));
    session.handle(call("c2", "fail", 5_000));
    assert_eq!(
        next_uplink(&mut rx).await,
        ControlUplink::UiResult(UiResult::err("c2", UiError::new("TAB_GONE", "tab closed")))
    );
}

#[tokio::test]
async fn not_ready_answers_ui_busy() {
    let (mut session, mut rx) = session_with(Arc::new(FakeDispatcher::default()));
    session.handle(call("c3", "busy", 5_000));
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
    let (mut session, mut rx) = session_with(Arc::new(UnwiredUiToolDispatcher));
    session.handle(call("c4", "list_panes", 5_000));
    let ControlUplink::UiBusy(busy) = next_uplink(&mut rx).await else {
        panic!("unwired dispatch must answer uiBusy");
    };
    assert_eq!(busy.call_id, "c4");
    assert!(busy.reason.unwrap().contains("list_panes"));
}

#[tokio::test]
async fn desktop_deadline_gives_up_with_ui_call_timeout() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = session_with(dispatcher.clone());
    session.handle(call("c5", "slow", 30));
    let ControlUplink::UiResult(result) = next_uplink(&mut rx).await else {
        panic!("timeout must answer uiResult");
    };
    assert_eq!(result.call_id, "c5");
    assert!(!result.ok);
    assert_eq!(result.error.unwrap().code, codes::UI_CALL_TIMEOUT);
    assert_eq!(session.in_flight_count(), 0);
    assert!(
        dispatcher.slow_dropped.load(Ordering::SeqCst),
        "work is abandoned"
    );
}

#[tokio::test]
async fn cancel_aborts_the_call_and_suppresses_its_result() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = session_with(dispatcher.clone());
    session.handle(call("c6", "slow", 60_000));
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
    let (mut session, _rx) = session_with(dispatcher.clone());
    session.handle(call("c7", "slow", 60_000));
    session.handle(call("c7", "slow", 60_000));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(session.in_flight_count(), 1);
}

#[tokio::test]
async fn dropping_the_session_aborts_in_flight_calls() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = session_with(dispatcher.clone());
    session.handle(call("c8", "slow", 60_000));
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

#[test]
fn snapshot_replays_workflows_and_pending_launches_as_local_events() {
    assert_eq!(
        snapshot_actions(&snapshot()),
        vec![
            ProviderAction::Emit {
                event: "workflow-changed".to_string(),
                payload: json!({ "id": "wf-1" }),
            },
            ProviderAction::Emit {
                event: "workflow-changed".to_string(),
                payload: json!({ "id": "wf-2" }),
            },
            ProviderAction::Emit {
                event: "orchestrator-launch-task".to_string(),
                payload: json!({ "sessionId": "sess-1", "taskId": "task-1", "title": null }),
            },
        ]
    );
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
        capabilities: Vec::new(),
        reason: None,
    });

    // 第一条连接：在途调用随断线中止。
    let (mut first, mut first_rx) = session_with(dispatcher.clone());
    assert_eq!(
        first.handle(welcome.clone()),
        vec![ProviderAction::PullSnapshot]
    );
    first.handle(call("c9", "slow", 60_000));
    drop(first);
    assert!(first_rx.recv().await.is_none());

    // 重连：新会话、重新 welcome、再拉一次快照，补播断线期间的启动。
    let (mut second, mut second_rx) = session_with(dispatcher);
    assert!(second.welcome().is_none());
    assert_eq!(second.handle(welcome), vec![ProviderAction::PullSnapshot]);
    assert_eq!(second.welcome().unwrap().lease_epoch, Some(4));
    assert_eq!(snapshot_actions(&snapshot()).len(), 3);
    second.handle(call("c10", "ok", 5_000));
    assert_eq!(
        next_uplink(&mut second_rx).await,
        ControlUplink::UiResult(UiResult::ok("c10", "ran 7"))
    );
}
