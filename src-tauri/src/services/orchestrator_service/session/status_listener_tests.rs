//! 阶段 2.6：状态机 listener → 通知端口（`subscribe_status_notification_listener`）。
//! 真实 `SessionStateMachine` 喂 hook 事件，`RecordingNotifier` 收通知；ToolRunning 的 60 秒
//! 复查用暂停时钟推进（定时器经注入的 spawner 落在测试运行时上）。
use super::test_support::*;
use super::*;
use std::time::Duration;

const SID: &str = "pty-1";

fn listening_app() -> TestApp {
    listening_app_with(Arc::new(DirectiveTestBackend::default()))
}

/// 注入的 spawner 捕获测试运行时的句柄（对应生产 `tauri::async_runtime::spawn` 用全局运行时），
/// 所以调用方不需要处在 tokio 上下文里。
fn listening_app_with(backend: Arc<DirectiveTestBackend>) -> TestApp {
    let app = AppState::for_test(backend);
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

/// 用户按 Esc 打断（终端状态 working → idle）不是「完成」。
#[tokio::test(start_paused = true)]
async fn interrupted_turn_sends_no_completion_notice() {
    let app = listening_app();
    hook(&app, "prompt-before", serde_json::json!({}));
    hook(&app, "turn-end", serde_json::json!({ "interrupted": true }));
    assert!(!calls(&app)
        .iter()
        .any(|call| matches!(call, NotifierCall::TurnEnd { .. })));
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
                summary: None,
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

/// 每次跃迁第一步就把新状态写回 backend（daemon 模式下前端轮询靠它看到细分状态），
/// 而且写回早于同一跃迁的通知：写回那一刻通知端口还没收到这次跃迁的调用。
#[tokio::test(start_paused = true)]
async fn status_is_written_back_to_backend_before_notifying() {
    use cc_panes_core::services::terminal_service::SessionStatus;
    let backend = Arc::new(DirectiveTestBackend::default());
    let app = listening_app_with(backend.clone());
    *backend.notifier_probe.lock().unwrap() = Some(app.notifier.clone());

    hook(&app, "prompt-before", serde_json::json!({}));
    hook(&app, "turn-end", serde_json::json!({}));
    hook(&app, "waiting-input", serde_json::json!({}));
    hook(&app, "session-end", serde_json::json!({}));

    let write = |status, notifier_calls_before| HookStatusWrite {
        session_id: SID.to_string(),
        status,
        notifier_calls_before: Some(notifier_calls_before),
    };
    assert_eq!(
        backend.hook_status_writes.lock().unwrap().clone(),
        vec![
            write(SessionStatus::Thinking, 0),
            write(SessionStatus::Idle, 0),
            write(SessionStatus::WaitingInput, 1),
            write(SessionStatus::Exited, 2),
        ]
    );
    assert_eq!(calls(&app).len(), 3, "TurnEnd、WaitingInput、SessionExited");
}

/// 给 [`SID`] 登记一个活跃的 runner instance。
fn register_runner_for_session(app: &TestApp) {
    app.state
        .runner_service
        .register_instance(
            None,
            "/proj",
            None,
            Some(SID),
            4242,
            "local",
            "npm run dev",
            "/proj",
        )
        .expect("register runner instance");
    assert_eq!(active_runners(app), 1);
}

fn active_runners(app: &TestApp) -> usize {
    app.state
        .runner_service
        .list_active_instances(None)
        .expect("list active runners")
        .len()
}

/// `pty-exit` 路径：不通知，但把关联的活跃 runner instance 标成已退出。
#[tokio::test(start_paused = true)]
async fn pty_exit_marks_active_runner_exited() {
    let app = listening_app();
    register_runner_for_session(&app);
    hook(&app, "prompt-before", serde_json::json!({}));
    app.state.session_state_machine.force_exited(SID);
    assert!(calls(&app).is_empty());
    assert_eq!(active_runners(&app), 0, "pty-exit 必须收掉 runner");
}

/// SessionEnd hook 路径：发「会话退出」通知，并把关联的活跃 runner instance 标成已退出。
#[tokio::test(start_paused = true)]
async fn session_end_notifies_and_marks_active_runner_exited() {
    let app = listening_app();
    register_runner_for_session(&app);
    hook(&app, "prompt-before", serde_json::json!({}));
    hook(&app, "session-end", serde_json::json!({}));
    assert_eq!(
        calls(&app),
        vec![NotifierCall::SessionExited {
            session_id: SID.to_string(),
            exit_code: 0,
        }]
    );
    assert_eq!(active_runners(&app), 0, "session-end 必须收掉 runner");
}

/// 生产里 listener 在 hook/PTY 线程上同步回调，那里没有 tokio 上下文。从普通 `std::thread`
/// 触发 ToolRunning：不得 panic，且注入的 spawner 仍把 60 秒复查排到运行时上。
#[tokio::test(start_paused = true)]
async fn tool_running_from_plain_thread_still_schedules_recheck() {
    let app = listening_app();
    let state_machine = app.state.session_state_machine.clone();
    std::thread::spawn(move || {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "前提：普通线程没有 tokio 上下文"
        );
        let event =
            cc_panes_core::services::session_state_machine::parse_cc_pane_event_name("tool-before")
                .expect("known event");
        state_machine.on_event(
            SID,
            &event,
            None,
            &serde_json::json!({ "tool_name": "Bash", "tool_use_id": "tool-a" }),
        );
    })
    .join()
    .expect("非 tokio 线程上的跃迁不得 panic");

    advance(Duration::from_secs(59)).await;
    assert!(calls(&app).is_empty());
    advance(Duration::from_secs(1)).await;
    assert_eq!(calls(&app), vec![slow_tool("tool-a")]);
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
    app.state
        .session_state_machine
        .note_last_reply(SID, "已停掉。".to_string());
    hook(&app, "turn-end", serde_json::json!({}));
    assert_eq!(
        calls(&app),
        vec![NotifierCall::TurnEnd {
            session_id: SID.to_string(),
            turn_seq: 2,
            summary: Some("已停掉。".to_string()),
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
    app.state.late_services.notify_popup = slot
        .late()
        .erased(|popup| popup as Arc<dyn cc_panes_orchestrator::host_ports::TurnClock>);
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
