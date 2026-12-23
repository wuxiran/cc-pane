//! 从 cc-panes-core 的 terminal_service_tests 随宿主搬来的纯宿主用例。

use super::*;
use crate::models::{StoreCheckpointOutcome, TerminalBufferMode, TerminalCheckpoint};

#[test]
fn test_replay_buffer_tracks_alternate_screen_mode() {
    let mut replay = ReplayBuffer::new(1024);

    replay.push("hello");
    assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Normal);

    replay.push("\x1b[?1049h");
    assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Alternate);

    replay.push("\x1b[?1049l");
    assert_eq!(replay.snapshot().buffer_mode, TerminalBufferMode::Normal);
}

#[test]
fn test_replay_buffer_trims_oldest_chunks_by_size() {
    let mut replay = ReplayBuffer::new(8);

    replay.push("1234");
    replay.push("5678");
    replay.push("90");

    let snapshot = replay.snapshot();
    assert_eq!(snapshot.data, "567890");
    assert_eq!(snapshot.buffer_mode, TerminalBufferMode::Normal);
}

// --- M3b-1: checkpoint 存储与 seq 记账 ---

fn test_checkpoint(replay: &ReplayBuffer, anchor_seq: u64) -> TerminalCheckpoint {
    TerminalCheckpoint {
        checkpoint_epoch: replay.epoch,
        anchor_seq,
        snapshot_ansi: "PHOTO".to_string(),
        buffer_mode: TerminalBufferMode::Normal,
        cols: 80,
        rows: 24,
        checkpointed_at_ms: 0,
    }
}

#[test]
fn checkpoint_store_accepts_valid_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    replay.push("world");

    let outcome = replay.store_checkpoint(test_checkpoint(&replay, 5));
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

    let recovery = replay.recovery_snapshot();
    let cp = recovery.checkpoint.expect("stored checkpoint");
    assert_eq!(cp.anchor_seq, 5);
    assert_eq!(cp.snapshot_ansi, "PHOTO");
    assert_eq!(recovery.delta, "world");
    assert_eq!(recovery.end_seq, 10);
    assert_eq!(recovery.checkpoint_epoch, replay.epoch);
}

#[test]
fn anchoring_trims_chunks_before_anchor_and_memory_shrinks() {
    // M3b-4：photo 接受后 anchor 之前的整段 chunk 被裁掉，内存不再随
    // 历史线性涨；照片经裁剪永不失效，恢复语义不变。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    replay.push("world");
    assert_eq!(replay.total_bytes, 10);

    let outcome = replay.store_checkpoint(test_checkpoint(&replay, 5));
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });
    // "hello"（整段位于 anchor 之前）被裁；"world" 保留
    assert_eq!(replay.total_bytes, 5);
    assert_eq!(replay.window_start_seq, 5);

    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_some());
    assert_eq!(recovery.delta, "world");
    // 旧端点：photo + 保留字节拼接串，画面完整
    assert_eq!(replay.snapshot().data, "PHOTOworld");
}

// --- B-4：查询序列在丢弃后能否经 desync 重放自愈（docs/71 §9.2）---

#[test]
fn recovery_delta_retains_query_sequences_the_emitter_dropped() {
    // 为什么这条能自愈：reader 线程先 replay.push()（terminal_service.rs:3588）
    // 再 batch_tx.send()（:3600），ReplayBuffer 完全不经过 emitter。所以 WS 有界
    // 队列整段跳过 / 前端 pendingBuffers 溢出丢掉的字节，**仍然在 ReplayBuffer
    // 里**——desync 后的 recovery delta 会把它们原样重放，前端 xterm 的
    // registerCsiHandler({final:"n"})（TerminalView.tsx:1110）随即补发 CPR，
    // 阻塞在 read 上的子进程得以解除。Orca 必须逐条丢弃路径打捞，是因为它的
    // keep-tail 丢弃层背后没有等价的 ReplayBuffer。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("before");
    // 这一段假设已被 emitter 整段跳过（desync），前端从未见过
    replay.push("\x1b[6n");
    replay.push("after");

    let recovery = replay.recovery_snapshot();
    assert!(
        recovery.delta.contains("\x1b[6n"),
        "被丢弃的 CPR 查询必须留在 recovery delta 里，否则子进程永久阻塞"
    );
}

#[test]
fn checkpoint_anchoring_never_trims_an_unanswered_query() {
    // 锚定裁剪（M3b-4）会丢掉 anchor 之前的整段 chunk，但不会丢掉“未被回答的
    // 查询”：前端只在 anchorCandidate() 非 null 时拍照，而它要求
    // received === written（terminalOutputSeqTracker.ts:109）——即 anchor 之前的
    // 每个字节都已写进 xterm、查询早已回过。所以被裁掉的查询必然是已回答的。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("\x1b[6n"); // 已被前端解析并回复过
    replay.push("tail");
    let anchor = replay.pushed_seq - "tail".len() as u64;

    let outcome = replay.store_checkpoint(test_checkpoint(&replay, anchor));
    assert_eq!(
        outcome,
        StoreCheckpointOutcome::Accepted { anchor_seq: anchor }
    );
    // 查询被裁走了，但它对应的画面效果已烘进 photo，且回复早已送达
    assert_eq!(replay.recovery_snapshot().delta, "tail");
}

#[test]
fn replay_eviction_is_the_only_path_that_loses_query_sequences() {
    // 残余挂起窗口：查询字节之后又产生了超过 LIVE_REPLAY_MAX_BYTES 的输出时，
    // evict_front（:814）把它挤出窗口 —— 这是全链路唯一让字节永久消失的地方。
    // 触发条件苛刻（发查询的程序此时正阻塞、产不出这些字节，需要第二个生产者），
    // 但不为零；若要加固，打捞逻辑只需挂在 evict_front 这一处，而非每条丢弃路径。
    let mut replay = ReplayBuffer::new(8);
    replay.push("\x1b[6n");
    replay.push("0123456789");

    let recovery = replay.recovery_snapshot();
    assert!(
        !recovery.delta.contains("\x1b[6n"),
        "本测试用于记录 evict 会丢查询这一事实；行为若变化需同步更新 docs/71 §9.2 B-4"
    );
}

#[test]
fn anchoring_never_splits_chunks_across_anchor() {
    // anchor 落 chunk 边界（seq 按 chunk 累加）；跨界 chunk 整段保留
    // ——「丢弃只能整段」不变式。
    let mut replay = ReplayBuffer::new(1024);
    replay.push("abc");
    replay.push("defgh");
    // anchor = 3（第一段末尾）：裁 "abc" 留 "defgh"
    let outcome = replay.store_checkpoint(test_checkpoint(&replay, 3));
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 3 });
    assert_eq!(replay.recovery_snapshot().delta, "defgh");
    assert_eq!(replay.window_start_seq, 3);
}

#[test]
fn checkpoint_store_rejects_epoch_mismatch() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");

    let mut cp = test_checkpoint(&replay, 5);
    cp.checkpoint_epoch = replay.epoch.wrapping_add(1);
    assert_eq!(
        replay.store_checkpoint(cp),
        StoreCheckpointOutcome::RejectedEpochMismatch
    );
    assert!(replay.recovery_snapshot().checkpoint.is_none());
}

#[test]
fn checkpoint_store_rejects_stale_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    replay.push("world");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 8)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 8 }
    );

    // 等于现有锚点与小于现有锚点都算 stale。
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 8)),
        StoreCheckpointOutcome::RejectedStaleAnchor
    );
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 3)),
        StoreCheckpointOutcome::RejectedStaleAnchor
    );
}

#[test]
fn checkpoint_store_rejects_anchor_gap_after_front_drop() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("1234");
    replay.push("5678");
    replay.push("90");
    // front-drop 丢掉 "1234"，窗口起点推到 4。
    assert_eq!(replay.window_start_seq, 4);

    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 2)),
        StoreCheckpointOutcome::RejectedAnchorGap
    );
}

#[test]
fn checkpoint_store_rejects_future_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 6)),
        StoreCheckpointOutcome::RejectedFutureAnchor
    );
}

#[test]
fn checkpoint_store_rejects_oversized_photo() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("hello");
    let mut cp = test_checkpoint(&replay, 5);
    cp.snapshot_ansi = "x".repeat(CHECKPOINT_SNAPSHOT_MAX_BYTES + 1);
    assert_eq!(
        replay.store_checkpoint(cp),
        StoreCheckpointOutcome::RejectedTooLarge
    );
}

#[test]
fn recovery_snapshot_without_checkpoint_returns_full_window() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("1234");
    replay.push("5678");
    replay.push("90");

    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_none());
    assert_eq!(recovery.delta, "567890");
    assert_eq!(recovery.delta, replay.snapshot().data);
    assert_eq!(recovery.end_seq, 10);
    assert_eq!(recovery.buffer_mode, TerminalBufferMode::Normal);
}

#[test]
fn recovery_snapshot_reports_delta_geometry_and_resize_offsets() {
    let mut replay = ReplayBuffer::new(1024);
    replay.record_geometry(80, 24);
    replay.push("ab");
    // UTF-16 offset：「中」1 码元、emoji 2 码元，与字节数不同。
    replay.push("中😀");
    replay.record_geometry(120, 30);
    replay.push("cd");
    replay.record_geometry(100, 30);

    let recovery = replay.recovery_snapshot();
    assert_eq!(recovery.delta, "ab中😀cd");
    assert_eq!(
        recovery.delta_geometry,
        Some(TerminalGeometry { cols: 80, rows: 24 })
    );
    assert_eq!(
        recovery.delta_resizes,
        vec![
            TerminalDeltaResize {
                offset: 5,
                cols: 120,
                rows: 30
            },
            TerminalDeltaResize {
                offset: 7,
                cols: 100,
                rows: 30
            },
        ]
    );
}

#[test]
fn geometry_marks_follow_window_eviction_and_checkpoint_anchor() {
    let mut replay = ReplayBuffer::new(8);
    replay.record_geometry(80, 24);
    replay.push("1234");
    replay.record_geometry(90, 24);
    // 同 seq 连发只留最后一次；改回前一条尺寸时合并掉。
    replay.record_geometry(95, 24);
    replay.push("5678");
    replay.record_geometry(100, 40);
    replay.record_geometry(90, 24);
    replay.record_geometry(100, 40);
    replay.push("90");

    // 窗口前移到 4：起点尺寸取「≤ 4 的最后一条」= 95x24。
    let recovery = replay.recovery_snapshot();
    assert_eq!(recovery.delta, "567890");
    assert_eq!(
        recovery.delta_geometry,
        Some(TerminalGeometry { cols: 95, rows: 24 })
    );
    assert_eq!(
        recovery.delta_resizes,
        vec![TerminalDeltaResize {
            offset: 4,
            cols: 100,
            rows: 40
        }]
    );
    assert_eq!(replay.geometry_marks.len(), 2);

    // 照片锚在 8：delta 从 anchor 起算，起点尺寸 100x40，无窗口内 resize。
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 8)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 8 }
    );
    let recovery = replay.recovery_snapshot();
    assert_eq!(recovery.delta, "90");
    assert_eq!(
        recovery.delta_geometry,
        Some(TerminalGeometry {
            cols: 100,
            rows: 40
        })
    );
    assert!(recovery.delta_resizes.is_empty());
}

#[test]
fn checkpoint_invalidated_when_front_drop_passes_anchor() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("abcd");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 4)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
    );

    // 窗口起点推到 4 == anchor：照片仍有效（delta 无缝）。
    replay.push("efgh");
    replay.push("ijkl");
    assert_eq!(replay.window_start_seq, 4);
    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_some());
    assert_eq!(recovery.delta, "efghijkl");

    // 窗口起点推过 anchor：照片作废，回落纯窗口 delta。
    replay.push("mnop");
    assert_eq!(replay.window_start_seq, 8);
    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_none());
    assert_eq!(recovery.delta, "ijklmnop");
}

#[test]
fn checkpoint_invalidated_when_shrink_passes_anchor() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("abcd");
    replay.push("efgh");
    replay.push("ijkl");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 4)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
    );

    // dead 转移路径就是 shrink：先缩到 anchor 边界（仍有效）。
    replay.shrink(8);
    assert_eq!(replay.window_start_seq, 4);
    assert!(replay.recovery_snapshot().checkpoint.is_some());

    // 再缩推过 anchor：照片作废。
    replay.shrink(4);
    assert_eq!(replay.window_start_seq, 8);
    let recovery = replay.recovery_snapshot();
    assert!(recovery.checkpoint.is_none());
    assert_eq!(recovery.delta, "ijkl");
}

#[test]
fn checkpoint_epochs_are_unique_across_buffers() {
    let first = ReplayBuffer::new(1024);
    let second = ReplayBuffer::new(1024);
    assert_ne!(first.epoch, second.epoch);
}

#[test]
fn checkpoint_seeded_reassembly_matches_reference_stream() {
    // seeded table-driven 重组测试（评审修订 5：不引 proptest）。
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    let mut rng = Lcg(0x5eed_2026);
    let mut replay = ReplayBuffer::new(16 * 1024);
    let mut reference = String::new();
    let mut anchor: Option<u64> = None;

    for round in 0..40 {
        let chunk_count = 1 + (rng.next() % 3) as usize;
        for _ in 0..chunk_count {
            // 偶发超大 chunk 触发 front-drop（可能推过锚点）。
            let len = if rng.next().is_multiple_of(7) {
                8 * 1024 + (rng.next() % 4096) as usize
            } else {
                1 + (rng.next() % 4096) as usize
            };
            let byte = b'a' + (rng.next() % 26) as u8;
            let chunk = String::from_utf8(vec![byte; len]).expect("ascii chunk");
            replay.push(&chunk);
            reference.push_str(&chunk);
        }

        // 随机时点拍照：anchor 取当时 pushed_seq（每轮至少 push 1 字节，
        // anchor 严格递增，必被接受）。
        if rng.next().is_multiple_of(3) {
            let anchor_seq = replay.pushed_seq;
            assert_eq!(
                replay.store_checkpoint(test_checkpoint(&replay, anchor_seq)),
                StoreCheckpointOutcome::Accepted { anchor_seq },
                "round {round}: photo at pushed_seq must be accepted"
            );
            anchor = Some(anchor_seq);
        }

        // seq 记账不变式。
        assert_eq!(replay.pushed_seq, reference.len() as u64, "round {round}");
        assert_eq!(
            replay.pushed_seq - replay.window_start_seq,
            replay.total_bytes as u64,
            "round {round}: window accounting"
        );

        let window_start = replay.window_start_seq as usize;
        // M3b-4 锚定后旧端点语义 = photo + 保留字节拼接串（画面完整）；
        // 无有效照片时仍是纯窗口。
        let photo_prefix = replay
            .checkpoint
            .as_ref()
            .filter(|cp| cp.anchor_seq >= replay.window_start_seq)
            .map(|cp| cp.snapshot_ansi.as_str())
            .unwrap_or("");
        assert_eq!(
            replay.snapshot().data,
            format!("{photo_prefix}{}", &reference[window_start..]),
            "round {round}: legacy snapshot == photo + window suffix"
        );

        let recovery = replay.recovery_snapshot();
        assert_eq!(recovery.end_seq, replay.pushed_seq, "round {round}");
        match (&recovery.checkpoint, anchor) {
            (Some(cp), Some(anchor_seq)) => {
                assert_eq!(cp.anchor_seq, anchor_seq, "round {round}");
                assert_eq!(
                    recovery.delta,
                    &reference[anchor_seq as usize..],
                    "round {round}: photo + delta 重组必须等于参考全流后缀"
                );
            }
            (None, stored) => {
                if let Some(anchor_seq) = stored {
                    assert!(
                        anchor_seq < replay.window_start_seq,
                        "round {round}: valid photo must be returned"
                    );
                    // 照片被 front-drop 推过锚点后失效，后续轮次按无照片对待。
                    anchor = None;
                }
                assert_eq!(
                    recovery.delta,
                    &reference[window_start..],
                    "round {round}: fallback delta == window"
                );
            }
            (Some(_), None) => {
                panic!("round {round}: photo returned before any was stored")
            }
        }
    }
}

#[test]
fn needs_checkpoint_requires_valid_photo_and_threshold_excess() {
    let mut replay = ReplayBuffer::new(1024);
    replay.push("12345");

    // 无照片不催——首拍由前端边沿触发。
    assert!(!replay.needs_checkpoint(0));

    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 5)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 5 }
    );
    // 锚点即最新：无新增字节，不催。
    assert!(!replay.needs_checkpoint(0));

    replay.push("abc");
    // 差 3 字节：阈值 3 不催（严格大于），阈值 2 催。
    assert!(!replay.needs_checkpoint(3));
    assert!(replay.needs_checkpoint(2));
}

#[test]
fn needs_checkpoint_false_after_window_pushes_past_anchor() {
    let mut replay = ReplayBuffer::new(8);
    replay.push("1234");
    assert_eq!(
        replay.store_checkpoint(test_checkpoint(&replay, 4)),
        StoreCheckpointOutcome::Accepted { anchor_seq: 4 }
    );
    // anchor == 窗口起点仍有效（delta 从锚点起完整保留），此时该催。
    replay.push("5678");
    replay.push("90ab");
    assert!(replay.needs_checkpoint(0));
    // front-drop 真正推过锚点 → 照片作废 → 回到"无照片不催"。
    replay.push("cdef");
    assert!(!replay.needs_checkpoint(0));
}
