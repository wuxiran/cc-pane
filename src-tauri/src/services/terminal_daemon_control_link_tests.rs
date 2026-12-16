use cc_panes_core::constants::events as EV;

use super::*;

#[test]
fn session_killed_control_message_maps_to_frontend_event() {
    let event =
        parse_control_event(r#"{"type":"sessionKilled","sessionId":"session-1","reason":"mcp"}"#)
            .expect("valid control message")
            .expect("known control message");

    let ControlAction::Emit(event) = event else {
        panic!("sessionKilled must stay a UI emit");
    };
    assert_eq!(event.name, EV::SESSION_KILLED);
    assert_eq!(
        event.payload,
        serde_json::json!({
            "sessionId": "session-1",
            "reason": "mcp",
        })
    );
}

/// daemon 模式下 PTY 在 daemon 进程里，resume id 只能经控制通道回到桌面。
/// 载荷必须原样透传：字段名对不上 `ResumeIdDetectedPayload` 就会反序列化失败，
/// launch_history 永远拿不到 resume id（表现为恢复出来的会话没有历史对话）。
#[test]
fn resume_id_detected_control_message_passes_payload_through() {
    let event = parse_control_event(
        r#"{"type":"resumeIdDetected","payload":{"sessionId":"pty-1","resumeSessionId":"resume-1","source":"issued","cliTool":"claude"}}"#,
    )
    .expect("valid control message")
    .expect("known control message");

    // resume id 必须走后端持久绑定，**不能**是受 WebView 门禁约束的 UI emit：
    // WebView 自愈期门禁为 false，走 emit 就会被吞掉、DB 永久不绑定。
    let ControlAction::BindResume(payload) = event else {
        panic!("resume id must bypass the WebView gate via BindResume");
    };
    assert_eq!(
        payload,
        serde_json::json!({
            "sessionId": "pty-1",
            "resumeSessionId": "resume-1",
            "source": "issued",
            "cliTool": "claude",
        })
    );
    // 载荷必须能反序列化成绑定层的类型——字段名对不上就会整条静默失败。
    let typed: crate::services::ResumeIdDetectedPayload =
        serde_json::from_value(payload).expect("payload must match ResumeIdDetectedPayload");
    assert_eq!(typed.session_id, "pty-1");
    assert_eq!(typed.resume_session_id, "resume-1");
    assert_eq!(typed.source, "issued");
}

#[test]
fn notifier_control_message_carries_session_and_exit_code() {
    let action = parse_control_event(
        r#"{"type":"notifier","event":"sessionExited","sessionId":"pty-9","exitCode":3}"#,
    )
    .expect("valid control message")
    .expect("known control message");

    assert_eq!(
        action,
        ControlAction::Notify {
            event: "sessionExited".to_string(),
            session_id: "pty-9".to_string(),
            exit_code: Some(3),
        }
    );
}

/// `nativeCliMissing` 要落 launch_history（记 failed + 撤回预发 id），与 resume id
/// 同理不能是受 WebView 门禁约束的 UI emit；其余 kind 维持 Emit。
#[test]
fn native_cli_missing_warning_bypasses_webview_gate_as_launch_failure() {
    let payload = serde_json::json!({
        "kind": "nativeCliMissing",
        "sessionId": "pty-7",
        "cliTool": "claude",
        "issuedResumeId": "issued-7",
        "reason": "native-cli-missing",
    });
    let message = serde_json::json!({ "type": "launchWarning", "payload": payload }).to_string();
    let action = parse_control_event(&message)
        .expect("valid control message")
        .expect("known control message");
    assert_eq!(action, ControlAction::LaunchFailure(payload));
}

/// waitingInput / cleanup 不带 exitCode，缺字段必须解析成 None 而不是失败。
#[test]
fn notifier_control_message_without_exit_code_parses() {
    let action =
        parse_control_event(r#"{"type":"notifier","event":"waitingInput","sessionId":"pty-9"}"#)
            .expect("valid control message")
            .expect("known control message");

    assert_eq!(
        action,
        ControlAction::Notify {
            event: "waitingInput".to_string(),
            session_id: "pty-9".to_string(),
            exit_code: None,
        }
    );
}

/// 补拍请求转成 WebView 事件（前端触发 serialize + 上传）。
#[test]
fn checkpoint_request_control_message_maps_to_frontend_event() {
    let event = parse_control_event(r#"{"type":"checkpointRequest","sessionId":"pty-3"}"#)
        .expect("valid control message")
        .expect("known control message");

    let ControlAction::Emit(event) = event else {
        panic!("checkpoint request stays a UI emit");
    };
    assert_eq!(event.name, EV::TERMINAL_CHECKPOINT_REQUEST);
    assert_eq!(event.payload, serde_json::json!({ "sessionId": "pty-3" }));
}

#[test]
fn launch_warning_control_message_passes_payload_through() {
    let event = parse_control_event(
        r#"{"type":"launchWarning","payload":{"kind":"profileMismatch","launchId":"proj-1"}}"#,
    )
    .expect("valid control message")
    .expect("known control message");

    let ControlAction::Emit(event) = event else {
        panic!("launch warning stays a UI emit");
    };
    assert_eq!(event.name, EV::TERMINAL_LAUNCH_WARNING);
    assert_eq!(
        event.payload,
        serde_json::json!({ "kind": "profileMismatch", "launchId": "proj-1" })
    );
}

/// 自然退出只能通知一次：hook 通道与 PTY 推断都会驱动同一个 notifier。
#[test]
fn session_exited_is_delivered_once_per_session() {
    let mut state = NotifierState::default();
    assert!(state.should_deliver("sessionExited", "s-1"));
    assert!(!state.should_deliver("sessionExited", "s-1"));
    // 另一条会话不受影响
    assert!(state.should_deliver("sessionExited", "s-2"));
}

#[test]
fn waiting_input_is_deduped_within_window() {
    let mut state = NotifierState::default();
    assert!(state.should_deliver("waitingInput", "s-1"));
    assert!(!state.should_deliver("waitingInput", "s-1"));
}

/// cleanup 清账：会话 id 复用（或重连后重建）时不能被旧记录永久压住。
#[test]
fn cleanup_resets_dedupe_state() {
    let mut state = NotifierState::default();
    assert!(state.should_deliver("sessionExited", "s-1"));
    assert!(state.should_deliver("cleanup", "s-1"));
    assert!(state.should_deliver("sessionExited", "s-1"));
}

/// 身份事件按 (session, resumeId) 去重：daemon 的留存是累积的，
/// 每次重连全量重放会变成一轮 DB 写风暴。
#[test]
fn identity_key_dedupes_repeated_replays() {
    let payload = serde_json::json!({
        "sessionId": "pty-1",
        "resumeSessionId": "resume-1",
        "source": "issued",
    });
    let mut applied = HashSet::new();
    let key = identity_key(&payload).expect("key");
    assert!(applied.insert(key.clone()));
    assert!(!applied.insert(key));
}

#[test]
fn identity_key_missing_fields_returns_none() {
    assert!(identity_key(&serde_json::json!({ "sessionId": "pty-1" })).is_none());
}

#[test]
fn unknown_control_message_is_ignored_for_forward_compatibility() {
    assert!(parse_control_event(r#"{"type":"futureEvent"}"#)
        .expect("unknown message must still parse")
        .is_none());
}

/// docs/123 §7：旧桌面忽略未知下行。`parse_control_event` / `DaemonControlMessage`
/// 就是旧桌面的解析器（本步没给它加变体，协议 v1 另走 `ControlDownlink::parse`），
/// daemon 发出的每条协议 v1 下行到它这里都只能是「忽略」。默认 `orchestrator.host =
/// desktop` 时新桌面也只走这条路。
#[test]
fn legacy_parser_ignores_every_protocol_v1_downlink() {
    for golden in cc_panes_api::control::fixtures::DOWNLINKS {
        assert_eq!(
            parse_control_event(golden.json).unwrap_or_else(|e| panic!("{}: {e}", golden.file)),
            None,
            "{} must be ignored by a pre-S7 desktop",
            golden.file
        );
    }
}

/// 自唤醒环回归守卫（docs/93）。
///
/// drain 用 `send_modify`（无条件通知）时，空 map 写回会把 `changed()` 重新置
/// ready，而调用方在 drain 前就 `mark_unchanged()` 了——没人消费这次通知，
/// 下一轮立刻 ready、再 drain 空 map、再通知，该 future 从此不回 Pending，
/// 烧满一整个 tokio worker（实测 3 秒 1900 万次，且不写任何日志）。
///
/// 这条测的是「排空一个已空的队列**不得**产生 changed 通知」——把
/// `send_if_modified` 换回 `send_modify` 立刻失败。
///
/// **不碰进程内的静态通道**：`output_ack_channel()` 是 `OnceLock` 单例，
/// 同一二进制里的测试并发跑会互相抢它（先写的值被别的测试 drain 掉，
/// 表现为莫名其妙的 `None`）。这里在本地建等价通道复刻同一形态，
/// 顺带让断言与真实实现共用 [`drain_output_acks_from`]。
#[tokio::test]
async fn draining_an_empty_queue_does_not_rewake_receivers() {
    let (tx, mut rx) = tokio::sync::watch::channel(HashMap::<String, u64>::new());
    rx.mark_unchanged();

    tx.send_modify(|pending| {
        pending.insert("spin-guard-session".to_string(), 42);
    });
    assert!(rx.changed().await.is_ok(), "真实上报必须唤醒接收方");
    rx.mark_unchanged();

    let taken = drain_output_acks_from(&tx);
    assert_eq!(taken.get("spin-guard-session"), Some(&42));

    // 第一次 drain 非空，会留下一次通知——消费掉它。
    let _ = tokio::time::timeout(std::time::Duration::from_millis(50), rx.changed()).await;
    rx.mark_unchanged();

    // 关键断言：队列已空，再 drain 不得再次唤醒。
    let drained_again = drain_output_acks_from(&tx);
    assert!(drained_again.is_empty());
    let rewoken = tokio::time::timeout(std::time::Duration::from_millis(80), rx.changed()).await;
    assert!(
        rewoken.is_err(),
        "排空已空队列不得产生 changed 通知，否则形成永久自唤醒环（docs/93）"
    );
}

/// max-merge 语义不能因为改了通知条件而丢：乱序到达的小值不得把游标拽回去。
#[test]
fn output_ack_keeps_max_merge_semantics() {
    let (tx, _rx) = tokio::sync::watch::channel(HashMap::<String, u64>::new());
    for seq in [100u64, 40, 250] {
        merge_output_ack(&tx, "merge-session".to_string(), seq);
    }
    let taken = drain_output_acks_from(&tx);
    assert_eq!(taken.get("merge-session"), Some(&250));
}
