use std::sync::Arc;
use std::time::Duration;

use cc_panes_api::control::{
    capabilities, codes, ControlDownlink, HostRole, OrchestratorHostState, ToolSurface, UiBusy,
    UiCall, UiCancel, UiCancelReason, UiError, UiProviderHello, UiResult,
};
use futures_util::FutureExt;
use serde_json::json;

use super::*;

fn hello(instance_id: &str) -> UiProviderHello {
    UiProviderHello {
        protocol: 1,
        instance_id: instance_id.to_string(),
        capabilities: vec![
            capabilities::UI_PROVIDER_V1.to_string(),
            capabilities::UI_CALL_HANDSHAKE_V1.to_string(),
        ],
        orchestrator_protocol: 1,
        app_version: "test".to_string(),
        bridge_endpoint: None,
    }
}

fn request(tool: &str, deadline: Duration) -> UiCallRequest {
    UiCallRequest {
        cancel: None,
        tool: tool.to_string(),
        surface: ToolSurface::Core,
        args: json!({ "k": 1 }),
        caller_launch_id: Some("launch-1".to_string()),
        caller_bot_id: None,
        deadline,
    }
}

fn cancel(call_id: &str, reason: UiCancelReason) -> UiCancel {
    UiCancel {
        call_id: call_id.to_string(),
        reason,
    }
}

/// 一条假的桌面连接。`next` 做的就是连接写端做的事：经 `DirectedReceiver::next`
/// 出队（取消优先、压下已撤销 / 已过期的调用），只是不 await。
struct Desktop {
    conn_id: u64,
    queue: DirectedQueue,
    rx: DirectedReceiver,
}

impl Desktop {
    fn connect(registry: &UiProviderRegistry, capacity: usize) -> Self {
        Self::connect_with(registry, capacity, MAX_IN_FLIGHT_PER_PROVIDER)
    }

    fn connect_with(registry: &UiProviderRegistry, capacity: usize, cancels: usize) -> Self {
        let conn_id = registry.next_connection_id();
        let (queue, rx) = DirectedQueue::channel_with(conn_id, capacity, cancels);
        Self { conn_id, queue, rx }
    }

    fn try_hello(
        &self,
        registry: &UiProviderRegistry,
        instance_id: &str,
    ) -> Result<UiProviderWelcome, WelcomeNotQueued> {
        registry.register(
            self.conn_id,
            &hello(instance_id),
            &self.queue,
            &OrchestratorHostState::vacant(),
        )
    }

    fn hello(&self, registry: &UiProviderRegistry, instance_id: &str) -> UiProviderWelcome {
        self.try_hello(registry, instance_id)
            .expect("welcome queued")
    }

    fn next(&mut self, registry: &UiProviderRegistry) -> Option<ControlDownlink> {
        self.rx.next(registry).now_or_never().flatten().map(|text| {
            ControlDownlink::parse(&text)
                .unwrap()
                .expect("protocol frame")
        })
    }

    async fn next_call(&mut self, registry: &UiProviderRegistry) -> UiCall {
        let text = tokio::time::timeout(Duration::from_secs(5), self.rx.next(registry))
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

async fn wait_pending(registry: &UiProviderRegistry, count: usize) {
    for _ in 0..500 {
        if registry.pending_count() == count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    panic!(
        "pending count stayed at {} (wanted {count})",
        registry.pending_count()
    );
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
        desktop.next(&registry),
        Some(ControlDownlink::UiProviderWelcome(welcome))
    );

    let task = spawn_call(&registry, "open_browser_tab", Duration::from_secs(5));
    let call = desktop.next_call(&registry).await;
    assert_eq!(call.tool, "open_browser_tab");
    assert_eq!(call.surface, ToolSurface::Core);
    assert_eq!(call.args, json!({ "k": 1 }));
    assert_eq!(call.caller_launch_id.as_deref(), Some("launch-1"));
    assert!(call.deadline_ms <= 5_000 && call.deadline_ms > 4_000);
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
    desktop.next(&registry);

    let task = spawn_call(&registry, "browser_click", Duration::from_secs(5));
    let call = desktop.next_call(&registry).await;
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
    desktop.next(&registry);

    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = desktop.next_call(&registry).await;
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
async fn timeout_of_a_sent_call_returns_ui_call_timeout_and_cancels_on_the_desktop() {
    let registry = Arc::new(UiProviderRegistry::with_grace(Duration::from_millis(20)));
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let started = std::time::Instant::now();
    let task = spawn_call(&registry, "list_panes", Duration::from_millis(30));
    let call = desktop.next_call(&registry).await;
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(error.code, codes::UI_CALL_TIMEOUT);
    assert!(!error.retryable);
    assert!(error.never_executed(), "never accepted, so never run");
    // 接单窗口要等满，不能提前判超时（窗口不加宽限，见 ui_provider_handshake 测试）。
    assert!(started.elapsed() >= Duration::from_millis(30));
    assert_eq!(registry.pending_count(), 0);

    assert_eq!(
        desktop.next(&registry),
        Some(ControlDownlink::UiCancel(cancel(
            &call.call_id,
            UiCancelReason::Timeout
        )))
    );
    // 超时后到的结果不再命中。
    assert!(!registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "late")));
}

#[tokio::test]
async fn dropping_a_sent_call_sends_client_cancelled() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let task = spawn_call(&registry, "browser_screenshot", Duration::from_secs(30));
    let call = desktop.next_call(&registry).await;
    // rmcp 在客户端取消时 drop 工具调用的 future。
    task.abort();
    let _ = task.await;
    assert_eq!(registry.pending_count(), 0);
    assert_eq!(
        desktop.next(&registry),
        Some(ControlDownlink::UiCancel(cancel(
            &call.call_id,
            UiCancelReason::ClientCancelled
        )))
    );
}

#[tokio::test]
async fn completed_call_does_not_send_a_cancel() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = desktop.next_call(&registry).await;
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "ok"));
    task.await.unwrap().unwrap();
    assert_eq!(
        desktop.next(&registry),
        None,
        "no uiCancel after a normal completion"
    );
}

/// review 必修项 1：调用还排在满队列里时超时 / 被丢弃，绝不能在之后被写上线、
/// 被桌面重新起算一整段 deadline 执行。
#[tokio::test]
async fn withdrawn_calls_stuck_in_a_saturated_queue_are_never_transmitted() {
    let registry = Arc::new(UiProviderRegistry::with_grace(Duration::from_millis(10)));
    // 容量 3：welcome + 两个 uiCall 把队列塞满。写端在此期间不出队（桌面卡住）。
    let mut desktop = Desktop::connect(&registry, 3);
    desktop.hello(&registry, "app-a");

    let timed_out = spawn_call(&registry, "browser_click", Duration::from_millis(20));
    wait_pending(&registry, 1).await;
    let dropped = spawn_call(&registry, "browser_fill", Duration::from_secs(30));
    wait_pending(&registry, 2).await;
    let refused = registry
        .call(request("browser_scroll", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(refused.code, codes::DESKTOP_BUSY, "queue is saturated");

    assert_eq!(
        timed_out.await.unwrap().unwrap_err().code,
        codes::UI_CALL_TIMEOUT
    );
    dropped.abort();
    let _ = dropped.await;
    assert_eq!(registry.pending_count(), 0);

    // 桌面恢复，写端排空：只有 welcome。两个撤销的调用既没写上线，也不需要 uiCancel。
    assert!(matches!(
        desktop.next(&registry),
        Some(ControlDownlink::UiProviderWelcome(_))
    ));
    assert_eq!(desktop.next(&registry), None);
}

/// 已写上线的调用被撤销时，取消走优先通道：普通队列满着也照样送达，并且先于排队帧。
#[tokio::test]
async fn cancel_of_a_sent_call_is_delivered_ahead_of_a_saturated_queue() {
    let registry = Arc::new(UiProviderRegistry::with_grace(Duration::from_millis(10)));
    let mut desktop = Desktop::connect(&registry, 2);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let first = spawn_call(&registry, "browser_click", Duration::from_millis(40));
    let sent = desktop.next_call(&registry).await;
    // 再塞两个把普通队列填满。
    let _b = spawn_call(&registry, "list_panes", Duration::from_secs(30));
    wait_pending(&registry, 2).await;
    let _c = spawn_call(&registry, "list_open_files", Duration::from_secs(30));
    wait_pending(&registry, 3).await;

    assert_eq!(
        first.await.unwrap().unwrap_err().code,
        codes::UI_CALL_TIMEOUT
    );
    assert_eq!(
        desktop.next(&registry),
        Some(ControlDownlink::UiCancel(cancel(
            &sent.call_id,
            UiCancelReason::Timeout
        ))),
        "cancel jumps the saturated queue"
    );
    assert_eq!(desktop.next_call(&registry).await.tool, "list_panes");
    assert_eq!(desktop.next_call(&registry).await.tool, "list_open_files");
}

/// 写出时把 `deadlineMs` 改成剩余预算：排队等过的时间不会还给桌面。
#[tokio::test]
async fn deadline_is_rewritten_to_the_remaining_budget_at_send_time() {
    let registry = Arc::new(UiProviderRegistry::default());
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let _task = spawn_call(&registry, "list_panes", Duration::from_millis(1_000));
    wait_pending(&registry, 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let call = desktop.next_call(&registry).await;
    assert!(
        call.deadline_ms <= 700 && call.deadline_ms > 0,
        "deadline_ms = {}",
        call.deadline_ms
    );
}

/// 在队列里就已经过期的调用不写上线（桌面拿到也只能立刻超时）。
#[tokio::test]
async fn call_that_expired_in_the_queue_is_suppressed() {
    let registry = Arc::new(UiProviderRegistry::with_grace(Duration::from_millis(300)));
    let mut desktop = Desktop::connect(&registry, 8);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let task = spawn_call(&registry, "list_panes", Duration::from_millis(20));
    wait_pending(&registry, 1).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(
        desktop.next(&registry),
        None,
        "expired call must not be sent"
    );
    assert_eq!(
        task.await.unwrap().unwrap_err().code,
        codes::UI_CALL_TIMEOUT
    );
    assert_eq!(
        desktop.next(&registry),
        None,
        "nothing to cancel: it was never sent"
    );
}

#[tokio::test]
async fn full_queue_returns_desktop_busy_without_dropping_anything() {
    let registry = Arc::new(UiProviderRegistry::default());
    // 容量 2：welcome 占 1，第一个 uiCall 占 1，第二个必须被拒。
    let mut desktop = Desktop::connect(&registry, 2);
    desktop.hello(&registry, "app-a");

    let first = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    wait_pending(&registry, 1).await;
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
        desktop.next(&registry),
        Some(ControlDownlink::UiProviderWelcome(_))
    ));
    let Some(ControlDownlink::UiCall(call)) = desktop.next(&registry) else {
        panic!("first uiCall must still be queued");
    };
    assert_eq!(call.tool, "list_panes");
    assert_eq!(desktop.next(&registry), None);

    // 排空之后恢复接单。
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "panes"));
    assert_eq!(first.await.unwrap(), Ok("panes".to_string()));
    let task = spawn_call(&registry, "list_open_files", Duration::from_secs(5));
    let call = desktop.next_call(&registry).await;
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "files"));
    assert_eq!(task.await.unwrap(), Ok("files".to_string()));
}

/// review 建议项 2：在途调用数有上限，不只是队列有界。
#[tokio::test]
async fn in_flight_limit_bounds_outstanding_calls_per_provider() {
    let registry = Arc::new(UiProviderRegistry::with_limits(
        Duration::from_millis(10),
        2,
    ));
    // 队列很宽：拦住第三个调用的只能是在途上限。
    let mut desktop = Desktop::connect_with(&registry, 16, 2);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let a = spawn_call(&registry, "browser_click", Duration::from_millis(40));
    let _a_call = desktop.next_call(&registry).await;
    let b = spawn_call(&registry, "browser_fill", Duration::from_millis(40));
    let _b_call = desktop.next_call(&registry).await;
    let error = registry
        .call(request("list_panes", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_BUSY);
    assert!(error.message.contains("in flight"), "{}", error.message);

    // 两个都超时：pending 清空，但两条 uiCancel 还没写上线，仍占名额。
    a.await.unwrap().unwrap_err();
    b.await.unwrap().unwrap_err();
    assert_eq!(registry.pending_count(), 0);
    let error = registry
        .call(request("list_panes", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(
        error.code,
        codes::DESKTOP_BUSY,
        "unsent cancels hold their slots"
    );

    // 写端把取消写出去之后名额归还。
    assert!(matches!(
        desktop.next(&registry),
        Some(ControlDownlink::UiCancel(_))
    ));
    assert!(matches!(
        desktop.next(&registry),
        Some(ControlDownlink::UiCancel(_))
    ));
    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = desktop.next_call(&registry).await;
    registry.on_result(desktop.conn_id, UiResult::ok(&call.call_id, "ok"));
    assert_eq!(task.await.unwrap(), Ok("ok".to_string()));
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
    a.next(&registry);
    b.next(&registry);
    assert_eq!(registry.provider_count(), 2);
    assert_eq!(registry.primary_instance().as_deref(), Some("app-b"));
    assert!(registry.is_primary(b.conn_id) && !registry.is_primary(a.conn_id));

    // 调用只到 primary。
    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = b.next_call(&registry).await;
    assert_eq!(
        a.next(&registry),
        None,
        "non-primary must not receive the call"
    );

    // 非属主连接的回执不算数。
    assert!(!registry.on_result(a.conn_id, UiResult::ok(&call.call_id, "spoof")));

    // primary 断开：在途调用以 DESKTOP_DISCONNECTED 结束，不迁移到 a。
    registry.unregister(b.conn_id);
    let error = task.await.unwrap().unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_DISCONNECTED);
    assert!(!error.retryable);
    assert_eq!(a.next(&registry), None, "in-flight call is not migrated");

    // 顺延到下一个。
    assert_eq!(registry.primary_instance().as_deref(), Some("app-a"));
    let task = spawn_call(&registry, "list_panes", Duration::from_secs(5));
    let call = a.next_call(&registry).await;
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

/// review 建议项 4：welcome 入不了队时这次 hello 不生效——primary 不变更，
/// 该连接原有的登记撤掉、在途调用 DESKTOP_DISCONNECTED，调用方据此关连接。
#[tokio::test]
async fn re_hello_against_a_saturated_queue_rolls_back_and_deregisters() {
    let registry = Arc::new(UiProviderRegistry::default());
    // 容量 1：a 的第一个 welcome 写出后，再塞一个 uiCall 就满了。
    let mut a = Desktop::connect(&registry, 1);
    let mut b = Desktop::connect(&registry, 8);
    a.hello(&registry, "app-a");
    a.next(&registry);
    b.hello(&registry, "app-b");
    b.next(&registry);
    // 让 a 重新成为 primary，再在它满着的队列上放一个在途调用。
    a.hello(&registry, "app-a");
    a.next(&registry);
    let in_flight = spawn_call(&registry, "list_panes", Duration::from_secs(30));
    wait_pending(&registry, 1).await;

    // 降回 b 当 primary 之后，a 在满队列上重发 hello：welcome 入不了队。
    b.hello(&registry, "app-b");
    let error = a.try_hello(&registry, "app-a").unwrap_err();
    assert_eq!(error, WelcomeNotQueued(QueueError::Full));
    assert_eq!(registry.primary_instance().as_deref(), Some("app-b"));
    assert_eq!(registry.provider_count(), 1, "a is deregistered");
    assert_eq!(
        in_flight.await.unwrap().unwrap_err().code,
        codes::DESKTOP_DISCONNECTED
    );
}

#[tokio::test]
async fn hello_without_ui_provider_capability_is_rejected_and_deregisters() {
    let registry = UiProviderRegistry::default();
    let mut a = Desktop::connect(&registry, 8);
    a.hello(&registry, "app-a");
    a.next(&registry);
    assert_eq!(registry.provider_count(), 1);

    let mut bare = hello("app-a");
    bare.capabilities.clear();
    let welcome = registry
        .register(a.conn_id, &bare, &a.queue, &OrchestratorHostState::vacant())
        .unwrap();
    assert!(!welcome.accepted && !welcome.primary);
    assert!(welcome
        .reason
        .unwrap()
        .contains(capabilities::UI_PROVIDER_V1));
    assert_eq!(registry.provider_count(), 0);
    assert!(matches!(
        a.next(&registry),
        Some(ControlDownlink::UiProviderWelcome(w)) if !w.accepted
    ));

    let mut zero = hello("app-z");
    zero.protocol = 0;
    assert!(
        !registry
            .register(a.conn_id, &zero, &a.queue, &OrchestratorHostState::vacant())
            .unwrap()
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
    let welcome = registry
        .register(a.conn_id, &hello("app-a"), &a.queue, &host)
        .unwrap();
    assert_eq!(welcome.host, HostRole::Daemon);
    assert_eq!(welcome.lease_epoch, Some(7));
}

#[tokio::test]
async fn hello_without_the_execution_handshake_is_rejected() {
    // S7 首版桌面：只声明 ui_provider_v1，收到 uiCall 就执行。daemon 不用它。
    let registry = UiProviderRegistry::default();
    let a = Desktop::connect(&registry, 8);
    let mut legacy = hello("app-old");
    legacy.capabilities = vec![capabilities::UI_PROVIDER_V1.to_string()];
    let welcome = registry
        .register(
            a.conn_id,
            &legacy,
            &a.queue,
            &OrchestratorHostState::vacant(),
        )
        .unwrap();
    assert!(!welcome.accepted && !welcome.primary);
    assert!(welcome
        .reason
        .unwrap()
        .contains(capabilities::UI_CALL_HANDSHAKE_V1));
    assert_eq!(registry.provider_count(), 0);
    let error = registry
        .call(request("browser_click", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_NOT_RUNNING);
}

#[path = "ui_provider_handshake_tests.rs"]
mod handshake;
