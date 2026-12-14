use std::sync::Arc;
use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, HostRole, OrchestratorHostState, ToolSurface, UiBusy,
    UiCall, UiCancelReason, UiError, UiProviderHello, UiResult,
};
use serde_json::json;
use tokio::sync::mpsc;

use super::*;

fn hello(instance_id: &str) -> UiProviderHello {
    UiProviderHello {
        protocol: 1,
        instance_id: instance_id.to_string(),
        capabilities: vec![capabilities::UI_PROVIDER_V1.to_string()],
        orchestrator_protocol: 1,
        app_version: "test".to_string(),
        bridge_endpoint: None,
    }
}

fn request(tool: &str, deadline: Duration) -> UiCallRequest {
    UiCallRequest {
        tool: tool.to_string(),
        surface: ToolSurface::Core,
        args: json!({ "k": 1 }),
        caller_launch_id: Some("launch-1".to_string()),
        deadline,
    }
}

struct Desktop {
    conn_id: u64,
    queue: DirectedQueue,
    rx: mpsc::Receiver<String>,
}

impl Desktop {
    fn connect(registry: &UiProviderRegistry, capacity: usize) -> Self {
        let (queue, rx) = DirectedQueue::channel(capacity);
        Self {
            conn_id: registry.next_connection_id(),
            queue,
            rx,
        }
    }

    fn hello(&self, registry: &UiProviderRegistry, instance_id: &str) -> UiProviderWelcome {
        registry.register(
            self.conn_id,
            &hello(instance_id),
            &self.queue,
            &OrchestratorHostState::vacant(),
        )
    }

    fn next(&mut self) -> Option<ControlDownlink> {
        self.rx.try_recv().ok().map(|text| {
            ControlDownlink::parse(&text)
                .unwrap()
                .expect("protocol frame")
        })
    }

    async fn next_call(&mut self) -> UiCall {
        let text = tokio::time::timeout(Duration::from_secs(5), self.rx.recv())
            .await
            .expect("uiCall within 5s")
            .expect("queue open");
        match ControlDownlink::parse(&text).unwrap() {
            Some(ControlDownlink::UiCall(call)) => call,
            other => panic!("expected uiCall, got {other:?}"),
        }
    }
}

fn spawn_call(
    registry: &Arc<UiProviderRegistry>,
    tool: &str,
    deadline: Duration,
) -> tokio::task::JoinHandle<Result<String, UiError>> {
    let registry = registry.clone();
    let request = request(tool, deadline);
    tokio::spawn(async move { registry.call(request).await })
}

#[tokio::test]
async fn call_without_provider_is_desktop_not_running() {
    let registry = UiProviderRegistry::default();
    let error = registry
        .call(request("list_panes", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_NOT_RUNNING);
    assert!(error.retryable);
    assert_eq!(registry.pending_count(), 0);
}

#[tokio::test]
async fn hello_is_welcomed_and_a_call_round_trips() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    let welcome = desktop.hello(&registry, "app-a");
    assert!(welcome.accepted && welcome.primary);
    assert_eq!(welcome.host, HostRole::Vacant);
    assert_eq!(
        desktop.next(),
        Some(ControlDownlink::UiProviderWelcome(welcome))
    );

    let task = spawn_call(&registry, "open_browser_tab", Duration::from_secs(5));
    let call = desktop.next_call().await;
    assert_eq!(call.tool, "open_browser_tab");
    assert_eq!(call.surface, ToolSurface::Core);
    assert_eq!(call.args, json!({ "k": 1 }));
    assert_eq!(call.caller_launch_id.as_deref(), Some("launch-1"));
    assert_eq!(call.deadline_ms, 5_000);
    assert_eq!(registry.pending_count(), 1);

    assert!(registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "tab-1")));
    assert_eq!(task.await.unwrap(), Ok("tab-1".to_string()));
    assert_eq!(registry.pending_count(), 0);
    // 迟到的重复结果直接丢。
    assert!(!registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "again")));
}

#[tokio::test]
async fn tool_error_result_is_passed_through() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next();

    let task = spawn_call(&registry, "browser_click", Duration::from_secs(5));
    let call = desktop.next_call().await;
    let failure = UiError::new("BROWSER_TAB_GONE", "tab closed");
    registry.on_result(
        desktop.conn_id,
        UiResult::err(&call.call_id, failure.clone()),
    );
    assert_eq!(task.await.unwrap(), Err(failure));
}

#[tokio::test]
async fn busy_reply_is_desktop_not_ready() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next();

    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = desktop.next_call().await;
    assert!(registry.on_busy(
        desktop.conn_id,
        UiBusy {
            call_id: call.call_id,
            reason: Some("frontend not ready".to_string()),
        },
    ));
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_NOT_READY);
    assert_eq!(error.message, "frontend not ready");
    assert_eq!(registry.pending_count(), 0);
}

#[tokio::test]
async fn timeout_returns_ui_call_timeout_and_cancels_on_the_desktop() {
    let registry = Arc::new(UiProviderRegistry::with_grace(Duration::from_millis(20)));
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next();

    let started = std::time::Instant::now();
    let error = registry
        .call(request("list_panes", Duration::from_millis(30)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::UI_CALL_TIMEOUT);
    assert!(!error.retryable);
    // deadline + 宽限都要等满，不能提前判超时。
    assert!(started.elapsed() >= Duration::from_millis(50));
    assert_eq!(registry.pending_count(), 0);

    let Some(ControlDownlink::UiCall(call)) = desktop.next() else {
        panic!("uiCall expected first");
    };
    let Some(ControlDownlink::UiCancel(cancel)) = desktop.next() else {
        panic!("uiCancel expected after timeout");
    };
    assert_eq!(cancel.call_id, call.call_id);
    assert_eq!(cancel.reason, UiCancelReason::Timeout);
    // 超时后到的结果不再命中。
    assert!(!registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "late")));
}

#[tokio::test]
async fn dropping_the_call_future_sends_client_cancelled() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next();

    // 外层超时丢弃内层 future，模拟 rmcp 在客户端取消时 drop 工具调用。
    let outer = tokio::time::timeout(
        Duration::from_millis(30),
        registry.call(request("browser_screenshot", Duration::from_secs(30))),
    )
    .await;
    assert!(
        outer.is_err(),
        "the call must still be pending when dropped"
    );
    assert_eq!(registry.pending_count(), 0);

    let Some(ControlDownlink::UiCall(call)) = desktop.next() else {
        panic!("uiCall expected");
    };
    assert_eq!(
        desktop.next(),
        Some(ControlDownlink::UiCancel(cancel(
            &call.call_id,
            UiCancelReason::ClientCancelled
        )))
    );
}

fn cancel(call_id: &str, reason: UiCancelReason) -> cc_panes_api::control::UiCancel {
    cc_panes_api::control::UiCancel {
        call_id: call_id.to_string(),
        reason,
    }
}

#[tokio::test]
async fn completed_call_does_not_send_a_cancel() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next();

    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = desktop.next_call().await;
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "ok"));
    task.await.unwrap().unwrap();
    assert_eq!(
        desktop.next(),
        None,
        "no uiCancel after a normal completion"
    );
}

#[tokio::test]
async fn full_queue_returns_desktop_busy_without_dropping_anything() {
    let registry = Arc::new(UiProviderRegistry::default());
    // 容量 2：welcome 占 1，第一个 uiCall 占 1，第二个必须被拒。
    let mut desktop = Desktop::connect(&registry, 2);
    desktop.hello(&registry, "app-a");

    let first = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    while registry.pending_count() == 0 {
        tokio::task::yield_now().await;
    }
    let error = registry
        .call(request("list_open_files", Duration::from_secs(5)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_BUSY);
    assert!(error.retryable);
    assert_eq!(
        registry.pending_count(),
        1,
        "refused call is not left pending"
    );

    // 已入队的两条都还在、顺序不变；被拒的那条从未入队（不会晚到）。
    assert!(matches!(
        desktop.next(),
        Some(ControlDownlink::UiProviderWelcome(_))
    ));
    let Some(ControlDownlink::UiCall(call)) = desktop.next() else {
        panic!("first uiCall must still be queued");
    };
    assert_eq!(call.tool, "list_panes");
    assert_eq!(desktop.next(), None);

    // 排空之后恢复接单。
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "panes"));
    assert_eq!(first.await.unwrap(), Ok("panes".to_string()));
    let task = spawn_call(&registry, "list_open_files", Duration::from_secs(5));
    let call = desktop.next_call().await;
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "files"));
    assert_eq!(task.await.unwrap(), Ok("files".to_string()));
}

#[tokio::test]
async fn closed_queue_is_desktop_disconnected() {
    let registry = UiProviderRegistry::default();
    let desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    drop(desktop.rx);
    let error = registry
        .call(request("list_panes", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_DISCONNECTED);
    assert_eq!(registry.pending_count(), 0);
}

#[tokio::test]
async fn multi_instance_picks_exactly_one_primary_by_latest_hello() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut a = Desktop::connect(&registry, 8);
    let mut b = Desktop::connect(&registry, 8);
    assert!(a.hello(&registry, "app-a").primary);
    assert!(b.hello(&registry, "app-b").primary);
    a.next();
    b.next();
    assert_eq!(registry.provider_count(), 2);
    assert_eq!(registry.primary_instance().as_deref(), Some("app-b"));
    assert!(registry.is_primary(b.conn_id) && !registry.is_primary(a.conn_id));

    // 调用只到 primary。
    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = b.next_call().await;
    assert_eq!(a.next(), None, "non-primary must not receive the call");

    // 非属主连接的回执不算数。
    assert!(!registry.on_result(a.conn_id, UiResult::ok(&call.call_id, "spoof")));

    // primary 断开：在途调用以 DESKTOP_DISCONNECTED 结束，不迁移到 a。
    registry.unregister(b.conn_id);
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_DISCONNECTED);
    assert!(!error.retryable);
    assert_eq!(a.next(), None, "in-flight call is not migrated");

    // 顺延到下一个。
    assert_eq!(registry.primary_instance().as_deref(), Some("app-a"));
    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = a.next_call().await;
    registry.on_result(a.conn_id, UiResult::ok(&call.call_id, "from a"));
    assert_eq!(task.await.unwrap(), Ok("from a".to_string()));
}

#[tokio::test]
async fn re_hello_makes_an_instance_primary_again() {
    let registry = UiProviderRegistry::default();
    let a = Desktop::connect(&registry, 8);
    let b = Desktop::connect(&registry, 8);
    a.hello(&registry, "app-a");
    b.hello(&registry, "app-b");
    assert!(a.hello(&registry, "app-a").primary);
    assert_eq!(registry.provider_count(), 2, "re-hello does not duplicate");
    assert_eq!(registry.primary_instance().as_deref(), Some("app-a"));
}

#[tokio::test]
async fn hello_without_ui_provider_capability_is_rejected_and_deregisters() {
    let registry = UiProviderRegistry::default();
    let mut a = Desktop::connect(&registry, 8);
    a.hello(&registry, "app-a");
    a.next();
    assert_eq!(registry.provider_count(), 1);

    let mut bare = hello("app-a");
    bare.capabilities.clear();
    let welcome = registry.register(a.conn_id, &bare, &a.queue, &OrchestratorHostState::vacant());
    assert!(!welcome.accepted && !welcome.primary);
    assert!(welcome
        .reason
        .unwrap()
        .contains(capabilities::UI_PROVIDER_V1));
    assert_eq!(registry.provider_count(), 0);
    assert!(matches!(
        a.next(),
        Some(ControlDownlink::UiProviderWelcome(w)) if !w.accepted
    ));

    let mut zero = hello("app-z");
    zero.protocol = 0;
    assert!(
        !registry
            .register(a.conn_id, &zero, &a.queue, &OrchestratorHostState::vacant())
            .accepted
    );
    assert_eq!(registry.provider_count(), 0);
}

#[tokio::test]
async fn welcome_reports_the_current_host_state() {
    let registry = UiProviderRegistry::default();
    let a = Desktop::connect(&registry, 8);
    let host = OrchestratorHostState {
        role: HostRole::Daemon,
        epoch: Some(7),
        port: Some(47821),
        lifecycle: "ready".to_string(),
    };
    let welcome = registry.register(a.conn_id, &hello("app-a"), &a.queue, &host);
    assert_eq!(welcome.host, HostRole::Daemon);
    assert_eq!(welcome.lease_epoch, Some(7));
}
