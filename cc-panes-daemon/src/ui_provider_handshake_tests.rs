//! 执行握手（docs/123 §4.2、S7 记录「S8 前置修复：出队后超时竞态」）。
//!
//! 全部跑在 `start_paused` 的虚拟时钟上：`time::advance` 精确推进到窗口 / 期限边界，
//! 调用 future 用 `poll!` 手动推进，不靠 sleep，也不靠调度顺序。

use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use futures_util::poll;
use tokio::time::advance;

use super::*;

type CallFuture<'a> = Pin<Box<dyn Future<Output = Result<String, UiError>> + 'a>>;

fn start<'a>(registry: &'a UiProviderRegistry, tool: &str, deadline: Duration) -> CallFuture<'a> {
    Box::pin(registry.call(request(tool, deadline)))
}

/// 推进一次：调用还在等（登记 / 计时器都已就位）。
async fn still_waiting(call: &mut CallFuture<'_>) {
    assert!(
        matches!(poll!(call.as_mut()), Poll::Pending),
        "call settled early"
    );
}

/// 推进一次：调用必须已经有结论。
async fn settled(call: &mut CallFuture<'_>) -> Result<String, UiError> {
    match poll!(call.as_mut()) {
        Poll::Ready(outcome) => outcome,
        Poll::Pending => panic!("call is still waiting"),
    }
}

fn accept(call_id: &str) -> UiAccept {
    UiAccept {
        call_id: call_id.to_string(),
    }
}

fn connected(registry: &UiProviderRegistry) -> Desktop {
    let mut desktop = Desktop::connect(registry, 8);
    desktop.hello(registry, "app-a");
    assert!(matches!(
        desktop.next(registry),
        Some(ControlDownlink::UiProviderWelcome(_))
    ));
    desktop
}

/// 写端出队一条 `uiCall`（此刻序列化、标 sent、改写剩余预算）。
fn serialize_call(desktop: &mut Desktop, registry: &UiProviderRegistry) -> UiCall {
    match desktop.next(registry) {
        Some(ControlDownlink::UiCall(call)) => call,
        other => panic!("expected uiCall, got {other:?}"),
    }
}

/// 把写端剩下的帧全部排空。
fn drain(desktop: &mut Desktop, registry: &UiProviderRegistry) -> Vec<ControlDownlink> {
    std::iter::from_fn(|| desktop.next(registry)).collect()
}

fn no_go(frames: &[ControlDownlink]) {
    assert!(
        !frames.iter().any(|f| matches!(f, ControlDownlink::UiGo(_))),
        "a uiGo was issued: {frames:?}"
    );
}

/// Codex 复审的原始场景：剩 100 ms 时 `uiCall` 已序列化，随后传输卡 3 s。
/// daemon 向调用方报了超时之后，桌面才收到 `uiCall`、回 `uiAccept`——它拿到的只能是
/// `uiCancel`，永远拿不到 `uiGo`，所以永远不会执行。
#[tokio::test(start_paused = true)]
async fn stalled_transport_after_serialization_never_gets_a_go() {
    let registry = UiProviderRegistry::default();
    let mut desktop = connected(&registry);

    let mut call = start(&registry, "browser_click", Duration::from_millis(100));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);
    assert_eq!(wire.deadline_ms, 100);

    // 传输卡住 3 s：远超接单窗口，也超过旧设计里的 2 s 宽限。
    advance(Duration::from_secs(3)).await;
    let error = settled(&mut call).await.unwrap_err();
    assert_eq!(error.code, codes::UI_CALL_TIMEOUT);
    assert!(error.never_executed());

    // 桌面终于收到 uiCall，回 uiAccept。
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Unknown
    );
    let frames = drain(&mut desktop, &registry);
    no_go(&frames);
    assert_eq!(
        frames,
        vec![ControlDownlink::UiCancel(cancel(
            &wire.call_id,
            UiCancelReason::Timeout
        ))]
    );
}

/// 窗口刚过、调用方的计时器还没来得及跑：`uiAccept` 在锁里就地判超时、回 `uiCancel`，
/// 调用方拿到的同样是「确定没执行」。
#[tokio::test(start_paused = true)]
async fn accept_arriving_after_the_window_is_refused_with_a_cancel() {
    let registry = UiProviderRegistry::default();
    let mut desktop = connected(&registry);
    let mut call = start(&registry, "browser_click", Duration::from_millis(100));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);

    advance(Duration::from_millis(100)).await;
    // 没再 poll 调用：判定只能来自 on_accept。
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Refused
    );
    let error = settled(&mut call).await.unwrap_err();
    assert_eq!(error.code, codes::UI_CALL_TIMEOUT);
    let frames = drain(&mut desktop, &registry);
    no_go(&frames);
    assert_eq!(
        frames,
        vec![ControlDownlink::UiCancel(cancel(
            &wire.call_id,
            UiCancelReason::Timeout
        ))]
    );
}

/// 窗口边界：差 1 ms 时放行，整段执行预算交给桌面。
#[tokio::test(start_paused = true)]
async fn accept_inside_the_window_goes_with_the_full_execution_budget() {
    let registry = UiProviderRegistry::default();
    let mut desktop = connected(&registry);
    let mut call = start(&registry, "browser_click", Duration::from_millis(100));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);
    advance(Duration::from_millis(99)).await;
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
    assert_eq!(
        drain(&mut desktop, &registry),
        vec![ControlDownlink::UiGo(UiGo {
            call_id: wire.call_id.clone(),
            deadline_ms: 100,
        })]
    );
    // 窗口过了也不再判 UI_CALL_TIMEOUT：已经放行，等执行结果。
    advance(Duration::from_millis(50)).await;
    still_waiting(&mut call).await;
    assert!(registry.on_result(desktop.conn_id, UiResult::ok(&wire.call_id, "clicked")));
    assert_eq!(settled(&mut call).await, Ok("clicked".to_string()));
}

/// 正常路径：恰好一次 `uiGo`；重复的 `uiAccept` 不再放行。
#[tokio::test(start_paused = true)]
async fn normal_path_goes_exactly_once() {
    let registry = UiProviderRegistry::default();
    let mut desktop = connected(&registry);
    let mut call = start(&registry, "open_browser_tab", Duration::from_secs(5));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);

    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Ignored,
        "duplicate accept"
    );
    let frames = drain(&mut desktop, &registry);
    assert_eq!(
        frames,
        vec![ControlDownlink::UiGo(UiGo {
            call_id: wire.call_id.clone(),
            deadline_ms: 5_000,
        })]
    );
    assert!(registry.on_result(desktop.conn_id, UiResult::ok(&wire.call_id, "tab-1")));
    assert_eq!(settled(&mut call).await, Ok("tab-1".to_string()));
    assert_eq!(registry.pending_count(), 0);
    assert!(
        drain(&mut desktop, &registry).is_empty(),
        "no cancel after success"
    );
}

/// 接单期间调用方取消（accept 还在路上）：撤销先发生，桌面只收到 `uiCancel`。
#[tokio::test(start_paused = true)]
async fn client_cancel_while_the_accept_is_in_flight_never_goes() {
    let registry = UiProviderRegistry::default();
    let mut desktop = connected(&registry);
    let mut call = start(&registry, "browser_fill", Duration::from_secs(5));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);

    drop(call); // rmcp 丢弃 future
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Unknown
    );
    let frames = drain(&mut desktop, &registry);
    no_go(&frames);
    assert_eq!(
        frames,
        vec![ControlDownlink::UiCancel(cancel(
            &wire.call_id,
            UiCancelReason::ClientCancelled
        ))]
    );
}

/// 先放行再取消：同一条优先 FIFO，桌面一定先见 `uiGo` 再见 `uiCancel`（中止执行）。
#[tokio::test(start_paused = true)]
async fn client_cancel_after_go_is_ordered_behind_the_go() {
    let registry = UiProviderRegistry::default();
    let mut desktop = connected(&registry);
    let mut call = start(&registry, "browser_fill", Duration::from_secs(5));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
    drop(call);
    assert_eq!(
        drain(&mut desktop, &registry),
        vec![
            ControlDownlink::UiGo(UiGo {
                call_id: wire.call_id.clone(),
                deadline_ms: 5_000,
            }),
            ControlDownlink::UiCancel(cancel(&wire.call_id, UiCancelReason::ClientCancelled)),
        ]
    );
}

/// 超时分类：没放行 → 窗口一到就是 `UI_CALL_TIMEOUT`（确定没执行，不加宽限）；
/// 放行后 → 执行预算 + 宽限到点才是 `UI_CALL_EXECUTION_TIMEOUT`（可能已执行）。
#[tokio::test(start_paused = true)]
async fn timeouts_are_classified_by_whether_the_call_was_released() {
    let registry = UiProviderRegistry::with_grace(Duration::from_secs(2));
    let mut desktop = connected(&registry);

    // 没放行的：恰好在 1 s 窗口处结束。
    let mut never = start(&registry, "browser_click", Duration::from_secs(1));
    still_waiting(&mut never).await;
    let never_wire = serialize_call(&mut desktop, &registry);
    advance(Duration::from_millis(999)).await;
    still_waiting(&mut never).await;
    advance(Duration::from_millis(1)).await;
    let error = settled(&mut never).await.unwrap_err();
    assert_eq!(error.code, codes::UI_CALL_TIMEOUT);
    assert!(error.never_executed());
    drain(&mut desktop, &registry);
    assert!(!registry.on_result(desktop.conn_id, UiResult::ok(&never_wire.call_id, "late")));

    // 放行的：放行时刻 + 1 s 预算 + 2 s 宽限。
    let mut released = start(&registry, "browser_click", Duration::from_secs(1));
    still_waiting(&mut released).await;
    let wire = serialize_call(&mut desktop, &registry);
    advance(Duration::from_millis(500)).await;
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
    advance(Duration::from_millis(2_999)).await;
    still_waiting(&mut released).await;
    advance(Duration::from_millis(1)).await;
    let error = settled(&mut released).await.unwrap_err();
    assert_eq!(error.code, codes::UI_CALL_EXECUTION_TIMEOUT);
    assert!(!error.never_executed(), "released calls may have run");
    assert!(
        error.message.contains("may have executed"),
        "{}",
        error.message
    );
    assert_eq!(
        drain(&mut desktop, &registry),
        vec![
            ControlDownlink::UiGo(UiGo {
                call_id: wire.call_id.clone(),
                deadline_ms: 1_000,
            }),
            ControlDownlink::UiCancel(cancel(&wire.call_id, UiCancelReason::Timeout)),
        ]
    );
}

/// 只有属主连接、且已经写上线的调用才能被接单。
#[tokio::test(start_paused = true)]
async fn accept_is_only_honoured_from_the_owner_for_a_transmitted_call() {
    let registry = UiProviderRegistry::default();
    let mut other = connected(&registry);
    let mut desktop = connected(&registry); // 最新 hello → primary
    let mut call = start(&registry, "browser_click", Duration::from_secs(5));
    still_waiting(&mut call).await;

    // 还没写上线：调用 id 只能是猜的，不放行。
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept("ui-1")),
        AcceptOutcome::Ignored
    );
    let wire = serialize_call(&mut desktop, &registry);
    assert_eq!(wire.call_id, "ui-1");
    assert_eq!(
        registry.on_accept(other.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Ignored,
        "non-owner"
    );
    assert!(drain(&mut other, &registry).is_empty());
    assert!(drain(&mut desktop, &registry).is_empty());
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
}

/// 未写出的 `uiGo` 占在途名额（优先通道因此永远不满），写出后归还。
#[tokio::test(start_paused = true)]
async fn unsent_go_holds_an_in_flight_slot() {
    let registry = UiProviderRegistry::with_limits(Duration::from_secs(2), 2);
    let mut desktop = Desktop::connect_with(&registry, 16, 2);
    desktop.hello(&registry, "app-a");
    desktop.next(&registry);

    let mut call = start(&registry, "browser_click", Duration::from_secs(5));
    still_waiting(&mut call).await;
    let wire = serialize_call(&mut desktop, &registry);
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
    // 在途 = 1 个调用 + 1 条未写出的 uiGo = 上限。
    let error = registry
        .call(request("list_panes", Duration::from_secs(1)))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_BUSY);
    assert!(matches!(
        desktop.next(&registry),
        Some(ControlDownlink::UiGo(_))
    ));
    let mut second = start(&registry, "list_panes", Duration::from_secs(1));
    still_waiting(&mut second).await;
    assert_eq!(
        registry.pending_count(),
        2,
        "slot returned once the go was written"
    );
}

fn negotiate_forwarding(desktop: &mut Desktop, registry: &UiProviderRegistry) {
    let mut message = hello("forwarder");
    message
        .capabilities
        .push(capabilities::UI_TOOL_FORWARD_V1.to_string());
    let welcome = registry
        .register(
            desktop.conn_id,
            &message,
            &desktop.queue,
            &OrchestratorHostState::vacant(),
        )
        .unwrap();
    assert!(welcome.accepted && welcome.primary);
    assert!(welcome
        .capabilities
        .iter()
        .any(|c| c == capabilities::UI_TOOL_FORWARD_V1));
    assert_eq!(
        desktop.next(registry),
        Some(ControlDownlink::UiProviderWelcome(welcome))
    );
}

#[tokio::test(start_paused = true)]
async fn forwarding_requires_the_current_primary_to_negotiate_even_after_rehello() {
    let registry = UiProviderRegistry::default();
    let mut standby = Desktop::connect(&registry, 8);
    let mut current = Desktop::connect(&registry, 8);
    negotiate_forwarding(&mut standby, &registry);
    negotiate_forwarding(&mut current, &registry);

    // 同一连接重发旧版 hello，仍可当 S7 primary，但不能转发，也不改投给支持转发的次席。
    let welcome = current.hello(&registry, "forwarder");
    assert!(welcome.accepted && welcome.primary);
    assert!(!welcome
        .capabilities
        .iter()
        .any(|c| c == capabilities::UI_TOOL_FORWARD_V1));
    assert_eq!(
        current.next(&registry),
        Some(ControlDownlink::UiProviderWelcome(welcome))
    );
    let error = registry
        .forward(request("list_panes", Duration::from_secs(5)))
        .now_or_never()
        .expect("reject before queuing")
        .unwrap_err();
    assert_eq!(error.code, codes::DESKTOP_NOT_READY);
    assert!(error.retryable && error.never_executed());
    assert_eq!(registry.pending_count(), 0);
    assert!(current.next(&registry).is_none());
    assert!(standby.next(&registry).is_none());

    registry.unregister(current.conn_id);
    let mut call = Box::pin(registry.forward(request("list_panes", Duration::from_secs(5))));
    assert!(poll!(call.as_mut()).is_pending());
    let wire = serialize_call(&mut standby, &registry);
    drop(call);
    assert_eq!(
        registry.on_accept(standby.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Unknown
    );
    assert_eq!(
        drain(&mut standby, &registry),
        vec![ControlDownlink::UiCancel(cancel(
            &wire.call_id,
            UiCancelReason::ClientCancelled
        ))]
    );
    assert_eq!(registry.pending_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn forwarding_preserves_protocol_failures_and_suppresses_late_go() {
    let registry = UiProviderRegistry::default();
    let mut desktop = Desktop::connect(&registry, 8);
    negotiate_forwarding(&mut desktop, &registry);
    let request = request("list_panes", Duration::from_millis(100));
    let mut call = Box::pin(registry.forward(request.clone()));
    assert!(poll!(call.as_mut()).is_pending());
    let wire = serialize_call(&mut desktop, &registry);
    advance(Duration::from_millis(100)).await;
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Refused
    );
    assert_eq!(call.await.unwrap_err().code, codes::UI_CALL_TIMEOUT);
    assert_eq!(
        drain(&mut desktop, &registry),
        vec![ControlDownlink::UiCancel(cancel(
            &wire.call_id,
            UiCancelReason::Timeout
        ))]
    );

    let mut call = Box::pin(registry.forward(request));
    assert!(poll!(call.as_mut()).is_pending());
    let wire = serialize_call(&mut desktop, &registry);
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Go
    );
    assert!(
        matches!(desktop.next(&registry), Some(ControlDownlink::UiGo(go)) if go.call_id == wire.call_id)
    );
    let error = UiError::new(codes::UI_TOOL_INVALID_PARAMS, "bad params");
    assert!(registry.on_result(desktop.conn_id, UiResult::err(&wire.call_id, error.clone())));
    assert_eq!(call.await, Ok(UiReply::Failed(error)));
}

#[tokio::test(start_paused = true)]
async fn cancellation_before_accept_wins_even_if_the_caller_has_not_polled_again() {
    let registry = UiProviderRegistry::default();
    let mut desktop = Desktop::connect(&registry, 8);
    negotiate_forwarding(&mut desktop, &registry);
    let ct = CancellationToken::new();
    let mut req = request("browser_click", Duration::from_secs(5));
    req.cancel = Some(ct.clone());
    let mut call = Box::pin(registry.forward(req));
    assert!(poll!(call.as_mut()).is_pending());
    let wire = serialize_call(&mut desktop, &registry);
    ct.cancel();
    assert_eq!(
        registry.on_accept(desktop.conn_id, accept(&wire.call_id)),
        AcceptOutcome::Refused
    );
    drop(call);
    assert_eq!(
        drain(&mut desktop, &registry),
        vec![ControlDownlink::UiCancel(cancel(
            &wire.call_id,
            UiCancelReason::ClientCancelled
        ))]
    );
    assert_eq!(registry.pending_count(), 0);
}
