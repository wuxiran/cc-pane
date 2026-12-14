//! 桌面侧执行握手（docs/123 §4.2、S7 记录「S8 前置修复：出队后超时竞态」）：
//! 桌面只在收到 `uiGo` 后执行。虚拟时钟（`start_paused`）+ 有界 yield，不靠 sleep。

use super::*;

async fn eventually(mut condition: impl FnMut() -> bool) {
    for _ in 0..100 {
        if condition() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("condition not reached within 100 yields");
}

fn timeout_cancel(call_id: &str) -> ControlDownlink {
    ControlDownlink::UiCancel(UiCancel {
        call_id: call_id.to_string(),
        reason: UiCancelReason::Timeout,
    })
}

async fn expect_accept(rx: &mut mpsc::Receiver<String>, call_id: &str) {
    assert_eq!(
        next_uplink(rx).await,
        ControlUplink::UiAccept(UiAccept {
            call_id: call_id.to_string(),
        })
    );
}

/// Codex 复审的场景在桌面侧：`uiCall` 因传输耽搁晚到（daemon 早已报超时），
/// 紧跟着到的是 `uiCancel`。桌面回了 `uiAccept`，但从未执行；之后哪怕再来一个
/// 乱序的 `uiGo` 也不执行。
#[tokio::test(start_paused = true)]
async fn late_call_followed_by_its_cancel_never_executes() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    session.handle(call("s1", "ok", 100));
    expect_accept(&mut rx, "s1").await;
    assert_eq!(
        dispatcher.calls.load(Ordering::SeqCst),
        0,
        "accept is not execution"
    );
    assert_eq!(session.awaiting_go_count(), 1);

    session.handle(timeout_cancel("s1"));
    assert_eq!(session.awaiting_go_count(), 0);
    session.handle(go("s1", 100));
    session.handle(call("s1", "ok", 100));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    assert_eq!(session.in_flight_count(), 0);
    assert_silent(&mut rx).await;
}

/// 接单期间被取消：`cancel` 报告它确实在等，之后什么也不执行。
#[tokio::test(start_paused = true)]
async fn cancel_during_accept_drops_the_call() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    session.handle(call("s2", "ok", 5_000));
    expect_accept(&mut rx, "s2").await;
    assert!(session.cancel("s2"), "the call was awaiting release");
    assert!(!session.cancel("s2"));
    session.handle(go("s2", 5_000));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    assert_silent(&mut rx).await;
}

/// 正常路径：执行恰好一次，而且只在 `uiGo` 之后；`uiGo` 的预算才是执行期限。
#[tokio::test(start_paused = true)]
async fn release_executes_exactly_once_with_the_go_budget() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    session.handle(call("s3", "slow", 1));
    expect_accept(&mut rx, "s3").await;
    // 远超 uiCall.deadlineMs 也没执行、也没放弃（还在等放行的宽限内）。
    tokio::time::advance(Duration::from_millis(500)).await;
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    assert_eq!(session.awaiting_go_count(), 1);

    session.handle(go("s3", 10_000));
    session.handle(go("s3", 10_000));
    session.handle(call("s3", "slow", 1));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    assert_eq!(session.in_flight_count(), 1);
    assert_eq!(session.awaiting_go_count(), 0);
    // 执行期限取自 uiGo（10 s），不是 uiCall 的 1 ms。
    tokio::time::advance(Duration::from_millis(9_999)).await;
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(session.in_flight_count(), 1, "still inside the uiGo budget");
    assert!(rx.try_recv().is_err());
    tokio::time::advance(Duration::from_millis(1)).await;
    eventually(|| session.in_flight_count() == 0).await;
    let text = rx.try_recv().expect("result queued at the deadline");
    let Some(ControlUplink::UiResult(result)) = ControlUplink::parse(&text).unwrap() else {
        panic!("execution timeout answers uiResult");
    };
    assert_eq!(result.error.unwrap().code, codes::UI_CALL_EXECUTION_TIMEOUT);
}

/// 一直等不到 `uiGo`：接单窗口 + [`GO_WAIT_SLACK`] 后放弃，迟到的 `uiGo` 不执行。
#[tokio::test(start_paused = true)]
async fn unreleased_call_is_abandoned_after_the_accept_window() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    session.handle(call("s4", "ok", 100));
    expect_accept(&mut rx, "s4").await;
    tokio::time::advance(Duration::from_millis(100) + GO_WAIT_SLACK - Duration::from_millis(1))
        .await;
    tokio::task::yield_now().await;
    assert_eq!(session.awaiting_go_count(), 1);
    tokio::time::advance(Duration::from_millis(1)).await;
    eventually(|| session.awaiting_go_count() == 0).await;

    session.handle(go("s4", 5_000));
    session.handle(call("s4", "ok", 100));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    assert_silent(&mut rx).await;
}

/// 旧 daemon（welcome 没声明握手）或还没收到 welcome：立刻 `uiBusy`，不执行、不等 `uiGo`。
#[tokio::test(start_paused = true)]
async fn without_a_negotiated_handshake_calls_are_declined_not_awaited() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = session_with(dispatcher.clone());
    for welcome in [None, Some(Vec::new())] {
        if let Some(capabilities) = welcome {
            session.handle(ControlDownlink::UiProviderWelcome(UiProviderWelcome {
                protocol: 1,
                accepted: true,
                primary: true,
                host: HostRole::Daemon,
                lease_epoch: None,
                capabilities,
                reason: None,
            }));
        }
        let id = format!("old-{}", session.welcome().is_some());
        session.handle(call(&id, "ok", 5_000));
        let ControlUplink::UiBusy(busy) = next_uplink(&mut rx).await else {
            panic!("old daemon gets uiBusy");
        };
        assert_eq!(busy.call_id, id);
        assert!(busy
            .reason
            .unwrap()
            .contains(capabilities::UI_CALL_HANDSHAKE_V1));
        assert_eq!(session.awaiting_go_count(), 0, "nothing waits for a uiGo");
        session.handle(go(&id, 5_000));
    }
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    assert_silent(&mut rx).await;
}

/// 新 daemon 的 welcome 被拒（比如本桌面缺能力）也不算协商成功。
#[tokio::test(start_paused = true)]
async fn rejected_welcome_does_not_enable_the_handshake() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = session_with(dispatcher.clone());
    session.handle(ControlDownlink::UiProviderWelcome(UiProviderWelcome {
        protocol: 1,
        accepted: false,
        primary: false,
        host: HostRole::Daemon,
        lease_epoch: None,
        capabilities: vec![capabilities::UI_CALL_HANDSHAKE_V1.to_string()],
        reason: Some("rejected".to_string()),
    }));
    session.handle(call("s6", "ok", 5_000));
    assert!(matches!(
        next_uplink(&mut rx).await,
        ControlUplink::UiBusy(_)
    ));
    session.handle(go("s6", 5_000));
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
}

/// 断线时等放行的调用一并丢掉：重连后的 `uiGo`（不会有，但防御）也找不到它。
#[tokio::test(start_paused = true)]
async fn dropping_the_session_discards_calls_awaiting_release() {
    let dispatcher = Arc::new(FakeDispatcher::default());
    let (mut session, mut rx) = ready_session(dispatcher.clone());
    session.handle(call("s7", "ok", 5_000));
    expect_accept(&mut rx, "s7").await;
    let table = session.calls.clone();
    drop(session);
    assert!(table.lock().awaiting.is_empty());
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
}
