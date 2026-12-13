//! 阶段 2.6：状态机 listener → 通知端口（`subscribe_status_notification_listener`）。
//! 真实 `SessionStateMachine` 喂 hook 事件，`RecordingNotifier` 收通知；ToolRunning 的 60 秒
//! 复查用暂停时钟推进（定时器经注入的 spawner 落在测试运行时上）。
use super::test_support::*;
use super::*;
use std::time::Duration;

const SID: &str = "pty-1";

fn listening_app() -> TestApp {
    let app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    let handle = tokio::runtime::Handle::current();
    subscribe_status_notification_listener(
        &app.state,
        app.turn_notify.clone(),
        Arc::new(move |timer| {
            handle.spawn(timer);
        }),
    );
    app
}

fn hook(app: &TestApp, event: &str, payload: serde_json::Value) {
    let event = cc_panes_core::services::session_state_machine::parse_cc_pane_event_name(event)
        .expect("known event");
    app.state
        .session_state_machine
        .on_event(SID, &event, None, &payload);
}

fn tool_before(app: &TestApp, tool_use_id: &str) {
    hook(
        app,
        "tool-before",
        serde_json::json!({ "tool_name": "Bash", "tool_use_id": tool_use_id }),
    );
}

fn calls(app: &TestApp) -> Vec<NotifierCall> {
    app.notifier.calls.lock().unwrap().clone()
}

/// 让已派出的定时器任务各跑一轮（登记 sleep 或收尾）。
async fn settle() {
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

/// 先让新派的定时器登记好 sleep，再推进虚拟时钟并让到期任务跑完。
async fn advance(duration: Duration) {
    settle().await;
    tokio::time::advance(duration).await;
    settle().await;
}

fn slow_tool(tool_use_id: &str) -> NotifierCall {
    NotifierCall::SlowTool {
        session_id: SID.to_string(),
        tool_name: "Bash".to_string(),
        tool_use_id: Some(tool_use_id.to_string()),
        seconds: 60,
    }
}

#[tokio::test(start_paused = true)]
async fn transitions_map_to_notifier_calls() {
    let app = listening_app();
    hook(&app, "prompt-before", serde_json::json!({}));
    assert!(calls(&app).is_empty(), "进入 Thinking 不通知");
    hook(&app, "turn-end", serde_json::json!({}));
    hook(&app, "waiting-input", serde_json::json!({}));
    hook(
        &app,
        "error",
        serde_json::json!({ "error_type": "rate_limit" }),
    );
    hook(&app, "session-end", serde_json::json!({}));
    assert_eq!(
        calls(&app),
        vec![
            NotifierCall::TurnEnd {
                session_id: SID.to_string(),
                turn_seq: 1,
            },
            NotifierCall::WaitingInput(SID.to_string()),
            NotifierCall::Error {
                session_id: SID.to_string(),
                error_type: Some("rate_limit".to_string()),
            },
            NotifierCall::SessionExited {
                session_id: SID.to_string(),
                exit_code: 0,
            },
        ]
    );
}

/// PTY 自然退出（`pty-exit`）只做 runner 记账，不发「会话退出」通知。
#[tokio::test(start_paused = true)]
async fn pty_exit_does_not_notify() {
    let app = listening_app();
    hook(&app, "prompt-before", serde_json::json!({}));
    app.state.session_state_machine.force_exited(SID);
    assert!(calls(&app).is_empty());
}

/// 本轮 AI 已发过富通知（turn_notify 标记）→ 桌面兜底的 TurnEnd 跳过；进入忙碌态清标记。
#[tokio::test(start_paused = true)]
async fn turn_end_fallback_is_skipped_once_rich_notification_was_sent() {
    let app = listening_app();
    hook(&app, "prompt-before", serde_json::json!({}));
    app.turn_notify.mark(SID, false);
    hook(&app, "turn-end", serde_json::json!({}));
    assert!(calls(&app).is_empty());

    hook(&app, "prompt-before", serde_json::json!({}));
    assert!(app.turn_notify.is_marked(SID).is_none(), "新一轮开始清标记");
    hook(&app, "turn-end", serde_json::json!({}));
    assert_eq!(
        calls(&app),
        vec![NotifierCall::TurnEnd {
            session_id: SID.to_string(),
            turn_seq: 2,
        }]
    );
}

/// 同一个 tool_use_id 持续 ToolRunning 满 60 秒才发「慢工具」通知，恰好 60 秒，不早不晚。
#[tokio::test(start_paused = true)]
async fn slow_tool_fires_after_exactly_sixty_seconds() {
    let app = listening_app();
    tool_before(&app, "tool-a");
    advance(Duration::from_secs(59)).await;
    assert!(calls(&app).is_empty());
    advance(Duration::from_secs(1)).await;
    assert_eq!(calls(&app), vec![slow_tool("tool-a")]);
    advance(Duration::from_secs(120)).await;
    assert_eq!(calls(&app), vec![slow_tool("tool-a")], "只复查一次");
}

/// 工具在 60 秒内结束：到点复查发现已不在 ToolRunning，不通知。
#[tokio::test(start_paused = true)]
async fn slow_tool_is_dropped_when_tool_finished() {
    let app = listening_app();
    tool_before(&app, "tool-a");
    advance(Duration::from_secs(30)).await;
    hook(
        &app,
        "tool-after",
        serde_json::json!({ "tool_use_id": "tool-a" }),
    );
    advance(Duration::from_secs(60)).await;
    assert!(calls(&app).is_empty());
}

/// 连续工具：第一个的定时器到点时 ToolRunning 已换成另一个 tool_use_id，不通知；
/// 第二个持续满 60 秒才通知它自己。
#[tokio::test(start_paused = true)]
async fn slow_tool_recheck_requires_same_tool_use_id() {
    let app = listening_app();
    tool_before(&app, "tool-a");
    advance(Duration::from_secs(30)).await;
    tool_before(&app, "tool-b");
    advance(Duration::from_secs(30)).await;
    assert!(calls(&app).is_empty(), "tool-a 的复查看到的是 tool-b");
    advance(Duration::from_secs(30)).await;
    assert_eq!(calls(&app), vec![slow_tool("tool-b")]);
}

/// NotifyPopupService 是惰性服务：listener 每次跃迁现查，注册之前的跃迁不计时，
/// 注册之后的下一次跃迁就开始计时，退出时清掉。
#[tokio::test(start_paused = true)]
async fn notify_popup_registered_later_is_used_by_next_transition() {
    let slot: LateSlot<crate::services::NotifyPopupService> = LateSlot::default();
    let mut app = AppState::for_test(Arc::new(DirectiveTestBackend::default()));
    app.state.late_services.notify_popup = slot.late();
    let handle = tokio::runtime::Handle::current();
    subscribe_status_notification_listener(
        &app.state,
        app.turn_notify.clone(),
        Arc::new(move |timer| {
            handle.spawn(timer);
        }),
    );
    assert_eq!(slot.resolutions(), 0, "注册 listener 时不解析");

    hook(&app, "prompt-before", serde_json::json!({}));
    assert_eq!(slot.resolutions(), 1);

    let popup = Arc::new(crate::services::NotifyPopupService::new());
    slot.register(popup.clone());
    tool_before(&app, "tool-a");
    assert_eq!(slot.resolutions(), 2);
    assert!(popup.turn_elapsed_ms(SID).is_some(), "注册后的跃迁开始计时");

    hook(&app, "session-end", serde_json::json!({}));
    assert!(popup.turn_elapsed_ms(SID).is_none(), "退出时清掉");
}
