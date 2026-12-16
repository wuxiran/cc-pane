use super::*;

/// 测试里的墙钟：与 `secs` 的 Instant 偏移一致（基准 = NOW_MS）。
const NOW_MS: u64 = 10_000_000_000;

fn info(id: &str, status: SessionStatus, exit_code: Option<i32>) -> SessionStatusInfo {
    info_at(id, status, exit_code, NOW_MS)
}

fn info_at(
    id: &str,
    status: SessionStatus,
    exit_code: Option<i32>,
    last_output_at: u64,
) -> SessionStatusInfo {
    let mut value = serde_json::json!({
        "sessionId": id,
        "status": status,
        "lastOutputAt": last_output_at,
        "pid": null,
        "updatedAt": 0,
    });
    if let Some(code) = exit_code {
        value["exitCode"] = code.into();
    }
    serde_json::from_value(value).expect("SessionStatusInfo")
}

fn secs(base: Instant, s: u64) -> Instant {
    base + Duration::from_secs(s)
}

#[test]
fn first_sighting_is_baseline_only() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    assert!(tracker
        .observe(t0, NOW_MS, &[info("a", SessionStatus::WaitingInput, None)])
        .is_empty());
    assert!(tracker
        .observe(t0, NOW_MS, &[info("b", SessionStatus::Exited, Some(1))])
        .is_empty());
}

#[test]
fn long_turn_finishing_notifies_short_turn_does_not() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Idle, None)]);
    tracker.observe(
        secs(t0, 1),
        NOW_MS,
        &[info("a", SessionStatus::Thinking, None)],
    );
    // 3 秒的轮次：不提醒（< MIN_TURN）
    assert!(tracker
        .observe(secs(t0, 4), NOW_MS, &[info("a", SessionStatus::Idle, None)])
        .is_empty());
    tracker.observe(
        secs(t0, 5),
        NOW_MS,
        &[info("a", SessionStatus::ToolRunning, None)],
    );
    let events = tracker.observe(
        secs(t0, 40),
        NOW_MS,
        &[info("a", SessionStatus::Idle, None)],
    );
    assert_eq!(
        events,
        vec![PushEvent {
            session_id: "a".into(),
            kind: PushEventKind::TurnFinished
        }]
    );
}

#[test]
fn busy_substates_do_not_reset_turn_start() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    tracker.observe(
        secs(t0, 5),
        NOW_MS,
        &[info("a", SessionStatus::ToolRunning, None)],
    );
    tracker.observe(
        secs(t0, 9),
        NOW_MS,
        &[info("a", SessionStatus::Compacting, None)],
    );
    let events = tracker.observe(
        secs(t0, 32),
        NOW_MS,
        &[info("a", SessionStatus::Idle, None)],
    );
    assert_eq!(events.len(), 1);
}

#[test]
fn waiting_notifies_and_is_throttled_within_window() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    let events = tracker.observe(
        secs(t0, 2),
        NOW_MS,
        &[info("a", SessionStatus::WaitingInput, None)],
    );
    assert_eq!(events[0].kind, PushEventKind::NeedsInput);
    tracker.observe(
        secs(t0, 3),
        NOW_MS,
        &[info("a", SessionStatus::ToolRunning, None)],
    );
    // 60 秒内再次等输入：节流
    assert!(tracker
        .observe(
            secs(t0, 20),
            NOW_MS,
            &[info("a", SessionStatus::WaitingInput, None)]
        )
        .is_empty());
    tracker.observe(
        secs(t0, 21),
        NOW_MS,
        &[info("a", SessionStatus::ToolRunning, None)],
    );
    let events = tracker.observe(
        secs(t0, 70),
        NOW_MS,
        &[info("a", SessionStatus::WaitingInput, None)],
    );
    assert_eq!(events.len(), 1);
}

#[test]
fn idle_waiting_flapping_is_ignored() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    assert_eq!(
        tracker
            .observe(
                secs(t0, 1),
                NOW_MS,
                &[info("a", SessionStatus::WaitingInput, None)]
            )
            .len(),
        1
    );
    // 不经过「忙」来回抖：REPEAT_WINDOW 过了也不报
    for step in 0..10u64 {
        let at = 30 + step * 30;
        tracker.observe(
            secs(t0, at),
            NOW_MS,
            &[info("a", SessionStatus::Idle, None)],
        );
        assert!(tracker
            .observe(
                secs(t0, at + 15),
                NOW_MS,
                &[info("a", SessionStatus::WaitingInput, None)]
            )
            .is_empty());
    }
    // 真正又忙了一轮再等输入：报
    tracker.observe(
        secs(t0, 340),
        NOW_MS,
        &[info("a", SessionStatus::Thinking, None)],
    );
    assert_eq!(
        tracker
            .observe(
                secs(t0, 350),
                NOW_MS,
                &[info("a", SessionStatus::WaitingInput, None)]
            )
            .len(),
        1
    );
}

#[test]
fn waiting_to_idle_is_not_a_finished_turn() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::WaitingInput, None)]);
    assert!(tracker
        .observe(
            secs(t0, 100),
            NOW_MS,
            &[info("a", SessionStatus::Idle, None)]
        )
        .is_empty());
}

#[test]
fn exit_always_notifies_with_code() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    tracker.observe(
        secs(t0, 1),
        NOW_MS,
        &[info("a", SessionStatus::WaitingInput, None)],
    );
    // 刚提醒过等输入，退出仍要提醒
    let events = tracker.observe(
        secs(t0, 2),
        NOW_MS,
        &[info("a", SessionStatus::Exited, Some(1))],
    );
    assert_eq!(events[0].kind, PushEventKind::Exited(Some(1)));
    assert_eq!(events[0].kind.body(), "已退出（1）");
    // 退出后不再重复
    assert!(tracker
        .observe(
            secs(t0, 3),
            NOW_MS,
            &[info("a", SessionStatus::Exited, Some(1))]
        )
        .is_empty());
}

#[test]
fn vanished_sessions_are_forgotten() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    tracker.observe(secs(t0, 1), NOW_MS, &[]);
    // 再出现视为新会话：只记基线
    assert!(tracker
        .observe(
            secs(t0, 60),
            NOW_MS,
            &[info("a", SessionStatus::Idle, None)]
        )
        .is_empty());
}

#[test]
fn stale_sessions_never_notify() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    let old = NOW_MS - STALE_OUTPUT.as_millis() as u64 - 1_000;
    // 很久没输出的「忙」会话（状态卡住）被 daemon 重置为空闲 / 回收退出：不报
    tracker.observe(
        t0,
        NOW_MS,
        &[info_at("a", SessionStatus::Thinking, None, old)],
    );
    tracker.observe(t0, NOW_MS, &[info_at("b", SessionStatus::Idle, None, old)]);
    assert!(tracker
        .observe(
            secs(t0, 40),
            NOW_MS,
            &[
                info_at("a", SessionStatus::Idle, None, old),
                info_at("b", SessionStatus::Exited, Some(1), old)
            ]
        )
        .is_empty());
    // 没有输出时间（0）也当旧的
    tracker.observe(
        secs(t0, 41),
        NOW_MS,
        &[info_at("c", SessionStatus::Idle, None, 0)],
    );
    assert!(tracker
        .observe(
            secs(t0, 42),
            NOW_MS,
            &[info_at("c", SessionStatus::WaitingInput, None, 0)]
        )
        .is_empty());
}

#[test]
fn poll_gap_rebaselines_everything() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    // 机器睡了 / daemon 断开很久：恢复后的第一张快照只记基线
    let after = secs(t0, MAX_GAP.as_secs() + 600);
    assert!(tracker
        .observe(after, NOW_MS, &[info("a", SessionStatus::Idle, None)])
        .is_empty());
    assert!(
        tracker
            .observe(
                after + Duration::from_secs(3),
                NOW_MS,
                &[info("a", SessionStatus::WaitingInput, None)]
            )
            .len()
            == 1
    );
}

#[test]
fn briefly_vanished_session_reappearing_is_baseline_not_event() {
    let mut tracker = TransitionTracker::new();
    let t0 = Instant::now();
    tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
    // daemon 重连时一张空快照
    tracker.observe(secs(t0, 3), NOW_MS, &[]);
    assert!(tracker
        .observe(
            secs(t0, 40),
            NOW_MS,
            &[info("a", SessionStatus::Exited, Some(1))]
        )
        .is_empty());
}

#[test]
fn bodies_are_chinese_short_text() {
    assert_eq!(PushEventKind::TurnFinished.body(), "做完了");
    assert_eq!(PushEventKind::NeedsInput.body(), "需要你输入");
    assert_eq!(PushEventKind::Exited(None).body(), "已退出");
    assert_eq!(PushEventKind::Failed.category(), "exited");
}
