#[test]
fn pending_geometry_is_taken_once_and_keeps_latest() {
    let gate = super::OutputFlowGate::new();
    assert!(gate.take_geometry().is_none());
    gate.note_geometry(120, 40);
    gate.note_geometry(200, 61);
    let geometry = gate.take_geometry().expect("geometry pending");
    assert_eq!((geometry.cols, geometry.rows), (200, 61));
    assert!(gate.take_geometry().is_none());
}

use super::*;
use std::sync::Arc;

#[test]
fn in_flight_tracks_sent_minus_acked() {
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(1000));
    assert_eq!(gate.in_flight(), 1000);

    assert_eq!(gate.note_acked(400), 400);
    assert_eq!(gate.in_flight(), 600);
}

#[test]
fn ack_is_idempotent_and_tolerates_reordering() {
    // 累计语义的全部意义：重复投递不重复计费，乱序到达不倒退。
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(1000));

    assert_eq!(gate.note_acked(600), 600);
    assert_eq!(gate.note_acked(600), 0, "重复 ACK 不应再次计费");
    assert_eq!(gate.note_acked(200), 0, "迟到的小 seq 不应让游标倒退");
    assert_eq!(gate.acked_seq(), 600);
    assert_eq!(gate.in_flight(), 400);
}

#[test]
fn a_lost_ack_self_heals_on_the_next_one() {
    // 增量 ACK 会让每次丢包变成永久债务；累计值下一次就把账补齐。
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(3000));
    // 假设 1000 那条 ACK 丢了，直接来 3000
    assert_eq!(gate.note_acked(3000), 3000);
    assert_eq!(gate.in_flight(), 0);
}

#[test]
fn ack_is_clamped_to_sent_so_in_flight_never_goes_negative() {
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(100));
    // 损坏或超前的 payload
    assert_eq!(gate.note_acked(u64::MAX), 100);
    assert_eq!(gate.in_flight(), 0);
    assert_eq!(gate.acked_seq(), 100);

    // 之后正常推进 sent 仍然自洽
    gate.note_sent(Some(500));
    assert_eq!(gate.in_flight(), 400);
}

#[test]
fn chunks_without_seq_are_not_counted_in_flight() {
    // 轮询降级路径 end_seq: None（terminal_daemon_event_bridge.rs:396-398）：
    // 上游不计账、前端不回执，两边天然对齐，无需特判。
    let gate = OutputFlowGate::new();
    gate.note_sent(None);
    gate.note_sent(None);
    assert_eq!(gate.in_flight(), 0);
}

#[test]
fn sent_seq_never_moves_backwards() {
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(500));
    gate.note_sent(Some(200));
    assert_eq!(gate.sent_seq(), 500);
}

// --- Stage 3：生产者暂停 ---

/// `armed_gate` 已消化掉的字节。后续算超水位值时要带上它，否则
/// `HIGH + 1 - ARMED_BASELINE` 恰好等于 HIGH，不满足严格大于。
const ARMED_BASELINE: u64 = 1;

/// 让 gate 进入"对端有回执能力"状态，否则闸门会一直降级放行。
fn armed_gate() -> OutputFlowGate {
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(ARMED_BASELINE));
    gate.note_acked(ARMED_BASELINE);
    gate
}

#[test]
fn parks_above_high_watermark_and_resumes_below_low() {
    let gate = armed_gate();
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    assert!(gate.is_parked());

    // 排空到 LOW 以下才放行
    gate.note_acked(PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE);
    assert!(!gate.is_parked());
}

#[test]
fn hysteresis_prevents_flapping_between_watermarks() {
    // 这条钉住"HIGH/LOW 差 8 倍是刻意的"：排空过程中每个 flush 切片都会调一次
    // note_acked，若按单一阈值判定就会 pause/resume 抖动一整轮。
    //
    // 注意 sent/acked 都是**累计值**，只增不减；in_flight 是二者之差。
    // 模拟排空 = 抬 acked 往 sent 靠。
    let gate = armed_gate();
    let mut sent = PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE;
    gate.note_sent(Some(sent));
    assert!(gate.is_parked());
    let pauses_after_first = gate.pause_count();

    // 让 in_flight 停在 HIGH 与 LOW 之间反复摆动：始终保持 parked，pause 计数不涨
    for step in 0..20u64 {
        // 排空到略低于 HIGH（仍远高于 LOW）
        let mid = PRODUCER_FLOW_HIGH_WATERMARK_BYTES - 1_000 - step;
        gate.note_acked(sent - mid);
        assert!(gate.in_flight() > PRODUCER_FLOW_LOW_WATERMARK_BYTES);
        assert!(gate.in_flight() < PRODUCER_FLOW_HIGH_WATERMARK_BYTES);
        assert!(gate.is_parked(), "中间区带不应放行");

        // 再灌一点回到 HIGH 之上
        sent += 5_000;
        gate.note_sent(Some(sent));
        assert!(gate.is_parked());
    }
    assert_eq!(
        gate.pause_count(),
        pauses_after_first,
        "滞回区内不应重复 park"
    );
}

#[test]
fn park_returns_immediately_when_cancelled() {
    // 拆除释放的核心：kill 时 reader 必须立刻醒来退出，否则终端永远卡住。
    let gate = armed_gate();
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    assert!(gate.is_parked());

    let cancelled = AtomicBool::new(true);
    let started = Instant::now();
    gate.park_if_paused(&cancelled);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "取消位已置时 park 必须立即返回，实际耗时 {:?}",
        started.elapsed()
    );
}

#[test]
fn release_wakes_a_parked_reader() {
    let gate = Arc::new(armed_gate());
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    assert!(gate.is_parked());

    let reader_gate = Arc::clone(&gate);
    let handle = std::thread::spawn(move || {
        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        reader_gate.park_if_paused(&cancelled);
        started.elapsed()
    });

    // 给 reader 一点时间真正睡进去，再释放
    std::thread::sleep(Duration::from_millis(50));
    gate.release();

    let elapsed = handle.join().expect("reader thread panicked");
    assert!(
        elapsed < PRODUCER_PAUSE_FAILSAFE,
        "release 应当在失效超时之前唤醒 reader，实际 {elapsed:?}"
    );
}

#[test]
fn ack_below_low_watermark_wakes_a_parked_reader() {
    let gate = Arc::new(armed_gate());
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));

    let reader_gate = Arc::clone(&gate);
    let handle = std::thread::spawn(move || {
        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        reader_gate.park_if_paused(&cancelled);
        started.elapsed()
    });

    std::thread::sleep(Duration::from_millis(50));
    // 正常路径：前端消化完毕，水位跌破 LOW
    gate.note_acked(PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE);

    let elapsed = handle.join().expect("reader thread panicked");
    assert!(
        elapsed < PRODUCER_PAUSE_FAILSAFE,
        "ACK 排空后应立刻唤醒，而不是等失效超时，实际 {elapsed:?}"
    );
}

#[test]
fn failsafe_timeout_releases_the_reader_even_while_still_flooded() {
    // 整套机制里最危险的一条：ACK 永远不来（前端崩了 / 消息丢了 / 对端卡死）时，
    // park 必须自己到点醒来。没有它，一条丢失的 ACK 就是永久静默的终端。
    // 用注入的短超时验证真实超时路径——置 cancelled 走的是另一条分支，测不到这里。
    let gate = OutputFlowGate::with_test_failsafe(Duration::from_millis(80));
    gate.note_sent(Some(ARMED_BASELINE));
    gate.note_acked(ARMED_BASELINE);
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    assert!(gate.is_parked());

    let cancelled = AtomicBool::new(false);
    let started = Instant::now();
    gate.park_if_paused(&cancelled); // 无人来 ACK，只能靠超时
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(60),
        "应当真的等过一轮失效窗口，实际 {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "不应等到生产超时，实际 {elapsed:?}"
    );
    assert!(!gate.is_parked(), "超时后必须放行一轮");

    // 失效重断言：水位依旧超标，下一批 emit 再次 park——否则持续洪流会在
    // 第一次超时之后跑脱缰（Orca PRODUCER_PAUSE_REASSERT_INTERVAL_MS 的理由）。
    gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 4));
    assert!(gate.is_parked());
    assert_eq!(gate.pause_count(), 2);
}

// --- Stage 5：交互快路 ---

#[test]
fn echo_right_after_a_keystroke_takes_the_fast_path() {
    let gate = OutputFlowGate::new();
    // 没有按键过 → 一律走合批
    assert!(!gate.is_interactive_echo(10));

    gate.note_input();
    assert!(gate.is_interactive_echo(10));
}

#[test]
fn bulk_output_never_takes_the_fast_path_even_right_after_a_keystroke() {
    // 按下回车后程序开始刷屏——那是刷屏不是回显，合批才是对的。
    let gate = OutputFlowGate::new();
    gate.note_input();
    assert!(!gate.is_interactive_echo(INTERACTIVE_OUTPUT_MAX_BYTES + 1));
    // 边界值本身仍算回显
    assert!(gate.is_interactive_echo(INTERACTIVE_OUTPUT_MAX_BYTES));
}

#[test]
fn empty_batches_never_take_the_fast_path() {
    let gate = OutputFlowGate::new();
    gate.note_input();
    assert!(!gate.is_interactive_echo(0));
}

#[test]
fn the_fast_path_closes_after_the_interactive_window() {
    // 窗口之外的小批输出是程序自发的（心跳、进度条），不该逐条 emit
    // 把 IPC 频率抬回优化之前。
    let gate = OutputFlowGate::new();
    gate.note_input();
    std::thread::sleep(INTERACTIVE_OUTPUT_WINDOW + Duration::from_millis(30));
    assert!(!gate.is_interactive_echo(10));
}

// --- Stage 4：投递卡死看门狗 ---

/// 把 gate 顶到超水位并 park 住，返回它。
fn flooded_gate(failsafe: Duration) -> OutputFlowGate {
    let gate = OutputFlowGate::with_test_failsafe(failsafe);
    gate.note_sent(Some(ARMED_BASELINE));
    gate.note_acked(ARMED_BASELINE);
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    assert!(gate.is_parked());
    gate
}

#[test]
fn consecutive_failsafe_timeouts_escalate_to_stalled() {
    // 一次超时是洪流下的正常抖动，不该惊动用户；连续多次才是"没人在消费"。
    let gate = flooded_gate(Duration::from_millis(40));
    let cancelled = AtomicBool::new(false);

    for round in 1..FAILSAFE_TIMEOUTS_BEFORE_DESYNC {
        assert_eq!(
            gate.park_if_paused(&cancelled),
            ParkOutcome::TimedOut,
            "第 {round} 轮不该升级"
        );
        gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * (round + 4)));
    }
    assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::Stalled);
}

#[test]
fn a_normal_wakeup_resets_the_stall_streak() {
    // 最容易写错的一条：若连击计数只增不清，偶发抖动累积起来早晚误判成卡死，
    // 于是好端端的终端每隔一阵就整屏重建一次。
    // failsafe 必须明显长于 ACK 线程的调度延迟——CI macOS runner 上 10ms vs 40ms
    // 会让第二次 park 先超时，streak 升到 2 误报 Stalled。
    let gate = Arc::new(flooded_gate(Duration::from_millis(800)));
    let cancelled = AtomicBool::new(false);

    // 先攒够一次超时
    assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::TimedOut);

    // 然后来一次正常唤醒：前端消化完毕
    gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 8));
    let waker = Arc::clone(&gate);
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        waker.note_acked(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 8);
    });
    assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::Resumed);
    handle.join().expect("waker thread panicked");

    // 计数已清零：下一次超时应当只是 TimedOut，不该直接判死
    gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 16));
    assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::TimedOut);
}

#[test]
fn stalled_resets_so_the_next_episode_starts_clean() {
    // 判死一次后计数归零：否则此后每一次超时都会立刻再判死，desync 刷屏。
    let gate = flooded_gate(Duration::from_millis(40));
    let cancelled = AtomicBool::new(false);

    for _ in 0..FAILSAFE_TIMEOUTS_BEFORE_DESYNC.saturating_sub(1) {
        assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::TimedOut);
        gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 8));
    }
    assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::Stalled);

    gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 16));
    assert_eq!(
        gate.park_if_paused(&cancelled),
        ParkOutcome::TimedOut,
        "判死后应从头累计，而不是每次都判死"
    );
}

#[test]
fn cancelled_and_unparked_paths_report_not_parked() {
    // 拆除路径不该被误记成卡死——kill 一个刷屏会话是正常操作，不是故障。
    let gate = flooded_gate(Duration::from_millis(40));
    let cancelled = AtomicBool::new(true);
    assert_eq!(gate.park_if_paused(&cancelled), ParkOutcome::NotParked);

    // SSH 的 disabled gate 同理
    let ssh = OutputFlowGate::disabled();
    assert_eq!(
        ssh.park_if_paused(&AtomicBool::new(false)),
        ParkOutcome::NotParked
    );
}

#[test]
fn kill_sequence_wakes_a_parked_reader_which_then_sees_the_cancel_flag() {
    // 端到端复现 kill 路径的顺序契约：**先置 cancelled 再 release**。
    // 顺序反了的话，被唤醒的 reader 会先看到"未取消 + 未 parked"就回头
    // read() 一个正在拆的 PTY；漏掉 release 则它要空等一整个失效窗口。

    let gate = Arc::new(armed_gate());
    let cancelled = Arc::new(AtomicBool::new(false));
    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    assert!(gate.is_parked());

    // 模拟 reader 循环：park → 醒来 → 检查取消位
    let reader_gate = Arc::clone(&gate);
    let reader_cancelled = Arc::clone(&cancelled);
    let handle = std::thread::spawn(move || {
        let started = Instant::now();
        reader_gate.park_if_paused(&reader_cancelled);
        let woke_cancelled = reader_cancelled.load(Ordering::Relaxed);
        (started.elapsed(), woke_cancelled)
    });

    std::thread::sleep(Duration::from_millis(50));
    // kill() 的顺序：cancelled 先，release 后（terminal_service.rs kill 路径）
    cancelled.store(true, Ordering::Relaxed);
    gate.release();

    let (elapsed, woke_cancelled) = handle.join().expect("reader thread panicked");
    assert!(
        elapsed < PRODUCER_PAUSE_FAILSAFE,
        "kill 必须立刻唤醒 reader，而不是等失效超时，实际 {elapsed:?}"
    );
    assert!(woke_cancelled, "reader 醒来时必须已经能看到取消位");
}

#[test]
fn a_gate_that_never_got_an_ack_never_parks() {
    // web 模式无回执通道、旧前端不认这条命令：in_flight 只会单调涨，
    // 按它判定会把窗口一开局就关死。
    let gate = OutputFlowGate::new();
    gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 100));
    assert!(!gate.is_parked());
    assert_eq!(gate.pause_count(), 0);

    let cancelled = AtomicBool::new(false);
    let started = Instant::now();
    gate.park_if_paused(&cancelled); // 必须立即返回
    assert!(started.elapsed() < Duration::from_millis(500));
}

#[test]
fn ssh_gates_never_park() {
    // 同主机多终端共享一个 ssh2 Session：停读一个 channel 会阻塞共享传输，
    // 且 keepalive 只在 read() 内部发，park 超 15s 直接掉线。
    let gate = OutputFlowGate::disabled();
    gate.note_sent(Some(1));
    gate.note_acked(1);
    gate.note_sent(Some(PRODUCER_FLOW_HIGH_WATERMARK_BYTES * 100));
    assert!(!gate.is_parked());
    assert_eq!(gate.pause_count(), 0);

    // 记账照常工作（有界通道与看门狗仍然生效）
    assert!(gate.in_flight() > PRODUCER_FLOW_HIGH_WATERMARK_BYTES);
}

#[test]
fn ever_acked_starts_false_so_the_gate_can_degrade() {
    // web 模式无 ACK 通道、旧前端不认这条命令——闸门必须靠这个标志放行，
    // 否则它们的窗口一开局就关死，生产者永久暂停。
    let gate = OutputFlowGate::new();
    assert!(!gate.ever_acked());
    assert!(gate.ack_silence().is_none());

    gate.note_sent(Some(10));
    gate.note_acked(10);
    assert!(gate.ever_acked());
    assert!(gate.ack_silence().is_some());
}

#[test]
fn diagnostics_snapshot_tracks_park_state() {
    let gate = armed_gate();
    gate.attach_session_id("s-diag");
    let idle = gate.diagnostics("s-diag");
    assert!(!idle.parked);
    assert!(idle.ever_acked);
    assert!(idle.park_enabled);
    assert_eq!(idle.failsafe_count, 0);

    gate.note_sent(Some(
        PRODUCER_FLOW_HIGH_WATERMARK_BYTES + 1 + ARMED_BASELINE,
    ));
    let flooded = gate.diagnostics("s-diag");
    assert!(flooded.parked);
    assert!(flooded.in_flight_bytes > PRODUCER_FLOW_HIGH_WATERMARK_BYTES);
    assert_eq!(flooded.pause_count, 1);
    assert_eq!(flooded.session_id, "s-diag");
}
