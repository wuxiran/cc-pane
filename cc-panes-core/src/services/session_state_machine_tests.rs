use super::*;
use cc_cli_adapters::ToolMatcher;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

fn empty_payload() -> serde_json::Value {
    json!({})
}

/// 一轮里没有心跳（Codex）但终端还在输出：不能被当成陈旧而显示空闲。
#[test]
fn recent_output_keeps_a_busy_session_busy() {
    let sm = SessionStateMachine::new();
    sm.on_event(
        "s",
        &CcPaneEvent::PromptBefore,
        None,
        &serde_json::json!({}),
    );
    let old = Instant::now()
        - std::time::Duration::from_secs(
            crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
        );
    sm.entries
        .lock()
        .unwrap()
        .get_mut("s")
        .unwrap()
        .last_hook_event_at = old;
    let now = current_epoch_millis();
    let query = |at| sm.status_for_query("s", SessionStatus::Thinking, at);
    assert_eq!(query(now), SessionStatus::Thinking);
    assert_eq!(query(now - RECENT_OUTPUT_MS - 1), SessionStatus::Idle);
}

#[test]
fn last_reply_rides_only_the_turn_it_belongs_to() {
    let sm = SessionStateMachine::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    sm.subscribe(Arc::new(move |t: &StateTransition| {
        if matches!(t.to, SessionStatus::Idle) {
            sink.lock().unwrap().push(t.last_message.clone());
        }
    }));
    let fire = |event: CcPaneEvent| sm.on_event("s", &event, None, &empty_payload());
    fire(CcPaneEvent::PromptBefore);
    sm.note_last_reply("s", "done".into());
    fire(CcPaneEvent::TurnEnd);
    fire(CcPaneEvent::PromptBefore);
    fire(CcPaneEvent::TurnEnd);
    sm.note_last_reply("s", "bye".into());
    fire(CcPaneEvent::SessionEnd);
    fire(CcPaneEvent::TurnEnd);
    assert_eq!(
        *seen.lock().unwrap(),
        [Some("done".to_string()), None, None]
    );
}

#[test]
fn session_init_then_prompt_then_turn_end_walks_through_states() {
    let sm = SessionStateMachine::new();
    let sid = "pty-1";
    let (_, s1) = sm.on_event(sid, &CcPaneEvent::SessionInit, None, &empty_payload());
    assert_eq!(s1, SessionStatus::Initializing);
    let (_, s2) = sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(s2, SessionStatus::Thinking);
    let (_, s3) = sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
    assert_eq!(s3, SessionStatus::Idle);
    let snap = sm.snapshot(sid).unwrap();
    assert_eq!(snap.turn_seq, 1);
}

fn osc(sm: &SessionStateMachine, sid: &str, event: CcPaneEvent, payload: serde_json::Value) {
    sm.on_event_with_channel(sid, &event, None, &payload, EventChannel::Osc);
}

fn agy_idle_payload() -> serde_json::Value {
    json!({"source": "osc", PRESERVE_ERROR_KEY: true})
}

/// 审阅 #5：HTTP 报 error（agy Stop hook 的 terminationReason=ERROR）之后 OSC 7501 的 idle
/// 不能把 Error 洗成 Idle，也不加 turn。
#[test]
fn agy_http_error_then_osc_idle_keeps_error() {
    let sm = SessionStateMachine::new();
    let sid = "pty-agy-error";
    osc(
        &sm,
        sid,
        CcPaneEvent::PromptBefore,
        json!({"source": "osc"}),
    );
    sm.on_event(sid, &CcPaneEvent::Error, None, &json!({"error": "boom"}));
    let turn_seq = sm.snapshot(sid).unwrap().turn_seq;

    osc(&sm, sid, CcPaneEvent::TurnEnd, agy_idle_payload());
    osc(&sm, sid, CcPaneEvent::SessionInit, agy_idle_payload());

    let snap = sm.snapshot(sid).unwrap();
    assert_eq!(snap.status, SessionStatus::Error);
    assert_eq!(snap.turn_seq, turn_seq);
    // 下一轮开始照常清掉 Error
    osc(
        &sm,
        sid,
        CcPaneEvent::PromptBefore,
        json!({"source": "osc"}),
    );
    assert_eq!(sm.snapshot(sid).unwrap().status, SessionStatus::Thinking);
}

/// 没有 Error 时 agy 的 idle（中途取消）照常结束一轮。
#[test]
fn agy_osc_idle_without_error_ends_the_turn() {
    let sm = SessionStateMachine::new();
    let sid = "pty-agy-cancel";
    osc(
        &sm,
        sid,
        CcPaneEvent::PromptBefore,
        json!({"source": "osc"}),
    );
    osc(&sm, sid, CcPaneEvent::TurnEnd, agy_idle_payload());
    let snap = sm.snapshot(sid).unwrap();
    assert_eq!(snap.status, SessionStatus::Idle);
    assert_eq!(snap.turn_seq, 1);
}

/// HTTP / OSC 交错：Stop hook（HTTP turn-end）与 OSC done（turn-end）同一轮只记一次，
/// 不论谁先到；之后的 OSC idle（done 之后）由检测器吞掉，这里不会出现。
#[test]
fn agy_mixed_http_and_osc_turn_end_counts_once_either_order() {
    for http_first in [true, false] {
        let sm = SessionStateMachine::new();
        let sid = "pty-agy-mixed";
        sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
        osc(
            &sm,
            sid,
            CcPaneEvent::PromptBefore,
            json!({"source": "osc"}),
        );
        if http_first {
            sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
            osc(&sm, sid, CcPaneEvent::TurnEnd, json!({"source": "osc"}));
        } else {
            osc(&sm, sid, CcPaneEvent::TurnEnd, json!({"source": "osc"}));
            sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
        }
        let snap = sm.snapshot(sid).unwrap();
        assert_eq!(snap.status, SessionStatus::Idle, "http_first={http_first}");
        assert_eq!(snap.turn_seq, 1, "http_first={http_first}");
    }
}

/// OSC 先报 waiting-input（工具审批），随后 HTTP 的 tool-after / OSC working 接着跑：
/// 交错到达不会卡在 WaitingInput。
#[test]
fn agy_mixed_waiting_input_then_resume_work() {
    let sm = SessionStateMachine::new();
    let sid = "pty-agy-approve";
    osc(
        &sm,
        sid,
        CcPaneEvent::PromptBefore,
        json!({"source": "osc"}),
    );
    osc(
        &sm,
        sid,
        CcPaneEvent::WaitingInput,
        json!({"source": "osc"}),
    );
    assert_eq!(
        sm.snapshot(sid).unwrap().status,
        SessionStatus::WaitingInput
    );
    sm.on_event(
        sid,
        &CcPaneEvent::ToolAfter(ToolMatcher::any()),
        None,
        &empty_payload(),
    );
    osc(
        &sm,
        sid,
        CcPaneEvent::PromptBefore,
        json!({"source": "osc"}),
    );
    assert_eq!(sm.snapshot(sid).unwrap().status, SessionStatus::Thinking);
    sm.on_event(sid, &CcPaneEvent::Error, None, &empty_payload());
    osc(&sm, sid, CcPaneEvent::Error, json!({"source": "osc"}));
    osc(&sm, sid, CcPaneEvent::TurnEnd, agy_idle_payload());
    assert_eq!(sm.snapshot(sid).unwrap().status, SessionStatus::Error);
}

#[test]
fn stale_busy_status_falls_back_to_idle_only_for_queries() {
    let sm = SessionStateMachine::new();
    let sid = "pty-stale-busy";
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    let snapshot = sm.snapshot(sid).expect("state entry");
    let query_time = snapshot.last_hook_event_at
        + std::time::Duration::from_secs(
            crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
        );

    assert_eq!(
        sm.status_for_query_at(sid, SessionStatus::Thinking, query_time),
        SessionStatus::Idle
    );
    assert_eq!(
        sm.snapshot(sid).expect("raw state remains").status,
        SessionStatus::Thinking
    );
}

#[test]
fn fresh_busy_status_does_not_fall_back_while_events_are_flowing() {
    let sm = SessionStateMachine::new();
    let sid = "pty-fresh-busy";
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    let snapshot = sm.snapshot(sid).expect("state entry");
    let query_time = snapshot.last_hook_event_at
        + std::time::Duration::from_secs(
            crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS - 1,
        );

    assert_eq!(
        sm.status_for_query_at(sid, SessionStatus::Thinking, query_time),
        SessionStatus::Thinking
    );
}

#[test]
fn automatic_submit_requires_stale_hook_and_stale_pty_output() {
    let sm = SessionStateMachine::new();
    let sid = "pty-stale-auto-submit";
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    let snapshot = sm.snapshot(sid).expect("state entry");
    let query_time = snapshot.last_hook_event_at
        + std::time::Duration::from_secs(
            crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
        );

    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, false, query_time),
        SessionStatus::Thinking,
        "display fallback must not authorize submit while PTY output is fresh"
    );
    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, true, query_time),
        SessionStatus::Idle,
        "stale hook plus stale PTY output may authorize submit"
    );
}

#[test]
fn automatic_submit_without_state_entry_fails_closed() {
    let sm = SessionStateMachine::new();

    assert_eq!(
        sm.status_for_automatic_submit_at(
            "pty-unobserved",
            SessionStatus::Idle,
            true,
            Instant::now(),
        ),
        SessionStatus::Initializing,
    );
}

#[test]
fn registered_session_requires_fresh_idle_or_dual_stale_baseline() {
    let sm = SessionStateMachine::new();
    let sid = "pty-registered";
    let registered_at = sm.register_for_automatic_submit(sid);

    assert_eq!(
        sm.status_for_automatic_submit_at(
            sid,
            SessionStatus::Idle,
            true,
            registered_at + std::time::Duration::from_secs(1),
        ),
        SessionStatus::Initializing,
    );
    assert_eq!(
        sm.status_for_automatic_submit_at(
            sid,
            SessionStatus::Idle,
            true,
            registered_at
                + std::time::Duration::from_secs(
                    crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS + 1,
                ),
        ),
        SessionStatus::Idle,
    );
}

#[test]
fn registered_idle_session_accepts_reference_short_settle_window() {
    let sm = SessionStateMachine::new();
    let sid = "pty-reference-fallback";
    let registered_at = sm.register_for_automatic_submit(sid);

    assert_eq!(
        sm.status_for_automatic_submit_at(
            sid,
            SessionStatus::Idle,
            true,
            registered_at + std::time::Duration::from_secs(7),
        ),
        SessionStatus::Idle,
        "a quiet idle session should use the short dual-silence fallback"
    );
}

#[test]
fn fresh_turn_end_waits_for_the_reference_pty_quiet_window() {
    let sm = SessionStateMachine::new();
    let sid = "pty-registered-turn-end";
    sm.register_for_automatic_submit(sid);
    sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());

    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, false, Instant::now(),),
        SessionStatus::Initializing,
    );
    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, true, Instant::now(),),
        SessionStatus::Idle,
    );
}

#[test]
fn automatic_submit_consumes_idle_until_a_fresh_observation() {
    let sm = SessionStateMachine::new();
    let sid = "pty-consume-idle";
    sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, false, Instant::now(),),
        SessionStatus::Idle
    );

    sm.mark_automatic_submit_started(sid);
    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, false, Instant::now(),),
        SessionStatus::Initializing
    );

    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Idle, false, Instant::now(),),
        SessionStatus::Idle
    );
}

#[test]
fn automatic_submit_accepts_explicit_waiting_input_without_stale_fallback() {
    let sm = SessionStateMachine::new();
    let sid = "pty-explicit-waiting-input";
    sm.on_event(sid, &CcPaneEvent::WaitingInput, None, &empty_payload());

    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::WaitingInput, false, Instant::now(),),
        SessionStatus::WaitingInput
    );
}

#[test]
fn tool_before_then_after_returns_to_thinking() {
    let sm = SessionStateMachine::new();
    let sid = "pty-2";
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    let payload = json!({"tool_name": "Edit", "tool_use_id": "tu-1"});
    let (_, s) = sm.on_event(
        sid,
        &CcPaneEvent::ToolBefore(ToolMatcher::any()),
        None,
        &payload,
    );
    assert_eq!(s, SessionStatus::ToolRunning);
    // 工具名存储在 snapshot 里
    let snap = sm.snapshot(sid).unwrap();
    assert_eq!(snap.current_tool_name.as_deref(), Some("Edit"));
    assert_eq!(snap.current_tool_summary, None);
    let (_, s) = sm.on_event(
        sid,
        &CcPaneEvent::ToolAfter(ToolMatcher::any()),
        None,
        &empty_payload(),
    );
    assert_eq!(s, SessionStatus::Thinking);
    let snap = sm.snapshot(sid).unwrap();
    assert!(snap.current_tool_name.is_none());
    assert!(snap.current_tool_summary.is_none());
}

#[test]
fn waiting_input_and_error_overrides() {
    let sm = SessionStateMachine::new();
    let sid = "pty-3";
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    sm.on_event(
        sid,
        &CcPaneEvent::WaitingInput,
        None,
        &json!({"tool_name": "Bash"}),
    );
    assert_eq!(
        sm.snapshot(sid).unwrap().status,
        SessionStatus::WaitingInput
    );
    sm.on_event(
        sid,
        &CcPaneEvent::Error,
        None,
        &json!({"error_type": "rate_limit"}),
    );
    assert_eq!(sm.snapshot(sid).unwrap().status, SessionStatus::Error);
}

#[test]
fn force_exited_emits_transition() {
    let sm = SessionStateMachine::new();
    let sid = "pty-4";
    let counter = Arc::new(AtomicUsize::new(0));
    let c = counter.clone();
    sm.subscribe(Arc::new(move |t: &StateTransition| {
        if t.to == SessionStatus::Exited {
            c.fetch_add(1, Ordering::SeqCst);
        }
    }));
    sm.on_event(sid, &CcPaneEvent::SessionInit, None, &empty_payload());
    sm.force_exited(sid);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    // 重复 force_exited 不再触发
    sm.force_exited(sid);
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}

#[test]
fn listeners_only_fire_on_real_change() {
    let sm = SessionStateMachine::new();
    let sid = "pty-5";
    let counter = Arc::new(AtomicUsize::new(0));
    let c = counter.clone();
    sm.subscribe(Arc::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
    }));
    // 首次 SessionInit：from=Initializing, to=Initializing → 不发跃迁
    sm.on_event(sid, &CcPaneEvent::SessionInit, None, &empty_payload());
    assert_eq!(counter.load(Ordering::SeqCst), 0);
    // PromptBefore：Initializing → Thinking，真变化
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(counter.load(Ordering::SeqCst), 1);
    // 再次 PromptBefore：Thinking → Thinking，不发
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(counter.load(Ordering::SeqCst), 1);
}

#[test]
fn transition_broadcast_only_publishes_notified_events() {
    let sm = SessionStateMachine::new();
    let sid = "pty-broadcast";
    let mut receiver = sm.subscribe_transitions();

    sm.on_event(sid, &CcPaneEvent::SessionInit, None, &empty_payload());
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    let transition = receiver.try_recv().expect("real transition is broadcast");
    assert_eq!(transition.pty_session_id, sid);
    assert_eq!(transition.to, SessionStatus::Thinking);
}

#[test]
fn transition_broadcast_recovers_with_a_fresh_subscription_after_lag() {
    let sm = SessionStateMachine::new();
    let sid = "pty-broadcast-lag";
    let mut lagged = sm.subscribe_transitions();
    sm.on_event(sid, &CcPaneEvent::SessionInit, None, &empty_payload());
    for index in 0..300 {
        let event = if index % 2 == 0 {
            CcPaneEvent::PromptBefore
        } else {
            CcPaneEvent::TurnEnd
        };
        sm.on_event(sid, &event, None, &empty_payload());
    }
    assert!(matches!(
        lagged.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
    ));

    let mut fresh = sm.subscribe_transitions();
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(
        fresh.try_recv().expect("fresh receiver remains usable").to,
        SessionStatus::Thinking
    );
}

#[test]
fn tool_before_notifies_even_when_status_stays_tool_running() {
    let sm = SessionStateMachine::new();
    let sid = "pty-6";
    let counter = Arc::new(AtomicUsize::new(0));
    let c = counter.clone();
    sm.subscribe(Arc::new(move |t: &StateTransition| {
        if t.to == SessionStatus::ToolRunning {
            c.fetch_add(1, Ordering::SeqCst);
        }
    }));

    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    sm.on_event(
        sid,
        &CcPaneEvent::ToolBefore(ToolMatcher::any()),
        None,
        &json!({"tool_name": "Read", "tool_use_id": "tu-1"}),
    );
    sm.on_event(
        sid,
        &CcPaneEvent::ToolBefore(ToolMatcher::any()),
        None,
        &json!({"tool_name": "Edit", "tool_use_id": "tu-2"}),
    );

    assert_eq!(counter.load(Ordering::SeqCst), 2);
    assert_eq!(
        sm.snapshot(sid).unwrap().current_tool_use_id.as_deref(),
        Some("tu-2")
    );
}

#[test]
fn cross_channel_duplicate_is_dropped() {
    let sm = SessionStateMachine::new();
    let sid = "pty-8";
    // HTTP 先到：Initializing → Thinking
    let (_, s) = sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(s, SessionStatus::Thinking);
    sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
    assert_eq!(sm.snapshot(sid).unwrap().turn_seq, 1);
    // 同一 turn-end 的 OSC 副本在窗口内到达 → 丢弃，turn_seq 不再自增
    let (from, to) = sm.on_event_with_channel(
        sid,
        &CcPaneEvent::TurnEnd,
        None,
        &empty_payload(),
        EventChannel::Osc,
    );
    assert_eq!((from, to), (SessionStatus::Idle, SessionStatus::Idle));
    assert_eq!(sm.snapshot(sid).unwrap().turn_seq, 1);
}

#[test]
fn osc_first_then_http_duplicate_is_also_dropped() {
    let sm = SessionStateMachine::new();
    let sid = "pty-9";
    let (_, s) = sm.on_event_with_channel(
        sid,
        &CcPaneEvent::WaitingInput,
        None,
        &empty_payload(),
        EventChannel::Osc,
    );
    assert_eq!(s, SessionStatus::WaitingInput);
    sm.on_event_with_channel(
        sid,
        &CcPaneEvent::TurnEnd,
        None,
        &empty_payload(),
        EventChannel::Osc,
    );
    let seq_before = sm.snapshot(sid).unwrap().turn_seq;
    // HTTP 副本晚到 → 丢弃
    sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
    assert_eq!(sm.snapshot(sid).unwrap().turn_seq, seq_before);
}

#[test]
fn reordered_osc_copy_is_still_deduped() {
    // A(Http) → B(Http) → A(Osc)：A 的 OSC 副本被 PTY 缓冲延迟到 B 之后，
    // 单槽记忆会漏掉它；多槽记忆必须仍然去重。
    let sm = SessionStateMachine::new();
    let sid = "pty-11";
    sm.on_event(sid, &CcPaneEvent::TurnEnd, None, &empty_payload());
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(sm.snapshot(sid).unwrap().turn_seq, 1);
    // turn-end 的 OSC 副本迟到
    sm.on_event_with_channel(
        sid,
        &CcPaneEvent::TurnEnd,
        None,
        &empty_payload(),
        EventChannel::Osc,
    );
    assert_eq!(sm.snapshot(sid).unwrap().turn_seq, 1);
    // 状态也不该被打回 Idle
    assert_eq!(sm.snapshot(sid).unwrap().status, SessionStatus::Thinking);
}

#[test]
fn same_channel_rapid_repeat_is_applied() {
    let sm = SessionStateMachine::new();
    let sid = "pty-10";
    // 同通道连续两次 tool-before 是真实事件（连续工具调用），不去重
    sm.on_event(
        sid,
        &CcPaneEvent::ToolBefore(ToolMatcher::any()),
        None,
        &json!({"tool_name": "Read", "tool_use_id": "tu-1"}),
    );
    sm.on_event(
        sid,
        &CcPaneEvent::ToolBefore(ToolMatcher::any()),
        None,
        &json!({"tool_name": "Edit", "tool_use_id": "tu-2"}),
    );
    assert_eq!(
        sm.snapshot(sid).unwrap().current_tool_use_id.as_deref(),
        Some("tu-2")
    );
}

#[test]
fn parse_cc_pane_event_name_round_trips() {
    for name in [
        "session-init",
        "session-resume",
        "session-end",
        "prompt-before",
        "tool-before",
        "tool-after",
        "turn-end",
        "before-compact",
        "waiting-input",
        "error",
    ] {
        let event = parse_cc_pane_event_name(name).expect(name);
        assert_eq!(cc_pane_event_name(&event), name);
    }
    assert!(parse_cc_pane_event_name("bogus").is_none());
}

fn compact(phase: CompactPhase) -> EventDetail {
    EventDetail {
        compact: Some(phase),
        ..EventDetail::default()
    }
}

/// 从给定事件之后的状态开始，压缩一次，返回（压缩中，压缩后）的状态。
fn compact_after(before: &[CcPaneEvent], start: CompactPhase) -> (SessionStatus, SessionStatus) {
    let sm = SessionStateMachine::new();
    for event in before {
        sm.on_event("s", event, None, &empty_payload());
    }
    let (_, during) = sm.on_event("s", &CcPaneEvent::BeforeCompact, None, compact(start));
    let finished = compact(CompactPhase::Finished);
    let (_, after) = sm.on_event("s", &CcPaneEvent::SessionResume, None, finished);
    (during, after)
}

#[test]
fn compaction_returns_to_where_the_session_was() {
    use CompactPhase::*;
    use SessionStatus::*;
    let idle = [CcPaneEvent::PromptBefore, CcPaneEvent::TurnEnd];
    let tool = [
        CcPaneEvent::PromptBefore,
        CcPaneEvent::ToolBefore(ToolMatcher::any()),
    ];
    let waiting = [CcPaneEvent::WaitingInput];
    // 空闲时自动压缩：全程空闲
    assert_eq!(compact_after(&idle, AutoStart), (Idle, Idle));
    assert_eq!(
        compact_after(&waiting, AutoStart),
        (WaitingInput, WaitingInput)
    );
    assert_eq!(compact_after(&idle, ManualStart), (Compacting, Idle));
    assert_eq!(compact_after(&tool, AutoStart), (Compacting, Thinking));
}

/// 两条 hook 异步上报可能颠倒，OSC 通道也不带触发方式：都不能让空闲会话卡在忙碌。
#[test]
fn idle_compaction_never_sticks_when_events_are_reordered_or_bare() {
    let sm = SessionStateMachine::new();
    sm.on_event("s", &CcPaneEvent::TurnEnd, None, &empty_payload());
    let finished = compact(CompactPhase::Finished);
    sm.on_event("s", &CcPaneEvent::SessionResume, None, finished);
    let auto = compact(CompactPhase::AutoStart);
    sm.on_event("s", &CcPaneEvent::BeforeCompact, None, auto);
    sm.on_event("s", &CcPaneEvent::BeforeCompact, None, &empty_payload());
    assert_eq!(sm.snapshot("s").unwrap().status, SessionStatus::Idle);
}

#[test]
fn finishing_a_compaction_is_not_reported_as_a_completed_turn() {
    let sm = SessionStateMachine::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    sm.on_event("s", &CcPaneEvent::TurnEnd, None, &empty_payload());
    sm.subscribe(Arc::new(move |t: &StateTransition| {
        sink.lock().unwrap().push((t.to, t.interrupted));
    }));
    let start = compact(CompactPhase::ManualStart);
    sm.on_event("s", &CcPaneEvent::BeforeCompact, None, start);
    let finished = compact(CompactPhase::Finished);
    sm.on_event("s", &CcPaneEvent::SessionResume, None, finished);
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (SessionStatus::Compacting, false),
            (SessionStatus::Idle, true)
        ]
    );
}

/// 空闲时自动压缩：屏幕连续输出把终端侧推断成忙碌，hook 这边一直是空闲。
/// 查询结果要回到空闲，压缩结束也要再广播一次空闲让终端侧收尾。
#[test]
fn a_busy_guess_from_the_screen_does_not_outlive_an_idle_compaction() {
    let sm = SessionStateMachine::new();
    sm.on_event("s", &CcPaneEvent::PromptBefore, None, &empty_payload());
    sm.on_event("s", &CcPaneEvent::TurnEnd, None, &empty_payload());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    sm.subscribe(Arc::new(move |t: &StateTransition| {
        sink.lock().unwrap().push((t.from, t.to, t.interrupted));
    }));
    let auto = compact(CompactPhase::AutoStart);
    sm.on_event("s", &CcPaneEvent::BeforeCompact, None, auto);
    let finished = compact(CompactPhase::Finished);
    sm.on_event("s", &CcPaneEvent::SessionResume, None, finished);
    assert_eq!(
        *seen.lock().unwrap(),
        [(SessionStatus::Idle, SessionStatus::Idle, true)]
    );

    let now = current_epoch_millis();
    let query = |stored, at| sm.status_for_query("s", stored, at);
    // 还在输出：照实显示
    assert_eq!(query(SessionStatus::Thinking, now), SessionStatus::Thinking);
    let quiet = now - RECENT_OUTPUT_MS - 1;
    assert_eq!(query(SessionStatus::Thinking, quiet), SessionStatus::Idle);
    assert_eq!(
        query(SessionStatus::ToolRunning, quiet),
        SessionStatus::Idle
    );
    // 等你回复不是「忙碌」，不受影响
    assert_eq!(
        query(SessionStatus::WaitingInput, quiet),
        SessionStatus::WaitingInput
    );
}

/// 一轮以 API 错误收尾（Claude Code 的 StopFailure → cc-pane `error`）：离开忙碌进 Error，
/// 广播带 error_type；之后查询 / 自动提交都不把它当成在跑，下一次提交 prompt 才回到 Thinking。
#[test]
fn stop_failure_moves_a_busy_turn_into_error_until_the_next_prompt() {
    let sm = SessionStateMachine::new();
    let sid = "pty-api-error";
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();
    sm.subscribe(Arc::new(move |t: &StateTransition| {
        sink.lock()
            .unwrap()
            .push((t.from, t.to, t.error_type.clone()));
    }));
    sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    let info = cc_cli_adapters::HookInfo {
        error_type: Some("authentication_failed".into()),
        ..Default::default()
    };
    let (from, to) = sm.on_event(sid, &CcPaneEvent::Error, None, &info);
    assert_eq!((from, to), (SessionStatus::Thinking, SessionStatus::Error));
    assert_eq!(
        seen.lock().unwrap().last().cloned(),
        Some((
            SessionStatus::Thinking,
            SessionStatus::Error,
            Some("authentication_failed".to_string())
        ))
    );
    // 陈旧忙碌的查询降级只针对忙碌态：Error 原样返回，不会被当成「运行中」或洗成空闲。
    assert_eq!(
        sm.status_for_query_at(sid, SessionStatus::Error, Instant::now()),
        SessionStatus::Error
    );
    assert_eq!(
        sm.status_for_automatic_submit_at(sid, SessionStatus::Error, true, Instant::now()),
        SessionStatus::Error
    );
    let (_, next) = sm.on_event(sid, &CcPaneEvent::PromptBefore, None, &empty_payload());
    assert_eq!(next, SessionStatus::Thinking);
}
