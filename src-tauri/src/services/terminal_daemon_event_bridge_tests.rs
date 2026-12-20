use super::*;

fn status(session_id: &str, status: SessionStatus, updated_at: u64) -> SessionStatusInfo {
    SessionStatusInfo {
        session_id: session_id.to_string(),
        status,
        status_source: None,
        last_output_at: updated_at,
        pid: Some(42),
        exit_code: None,
        current_tool_name: None,
        current_tool_use_id: None,
        current_tool_summary: None,
        updated_at,
        osc_progress: None,
        resource_policy: None,
        job_memory_warning: None,
        runtime_kind: None,
        wsl_distro: None,
        heavy_queue: None,
    }
}

#[test]
fn replay_snapshot_delta_returns_only_new_suffix() {
    assert_eq!(
        replay_snapshot_delta("\u{1b}[2Jready", "\u{1b}[2Jready\nnext"),
        SnapshotDelta::Delta("\nnext".to_string())
    );
    assert_eq!(
        replay_snapshot_delta("same", "same"),
        SnapshotDelta::Unchanged
    );
    assert_eq!(replay_snapshot_delta("", ""), SnapshotDelta::Unchanged);
    assert_eq!(
        replay_snapshot_delta("", "fresh"),
        SnapshotDelta::Delta("fresh".to_string())
    );
}

#[test]
fn replay_snapshot_delta_mismatch_is_desync_not_full_resend() {
    // M3b-0：前缀断裂（front-drop / photo rebase）绝不把整屏当增量重发——
    // 那会在前端 append 出重复画面。失配 = 不连续 = desync。
    assert_eq!(
        replay_snapshot_delta("old prefix", "new buffer"),
        SnapshotDelta::Mismatch
    );
    assert_eq!(
        replay_snapshot_delta("abcdef", "cdef-extended"),
        SnapshotDelta::Mismatch
    );
}

fn recovery(epoch: u64, end_seq: u64, text: &str) -> TerminalRecoverySnapshot {
    TerminalRecoverySnapshot {
        checkpoint: None,
        checkpoint_epoch: epoch,
        end_seq,
        delta: text.into(),
        buffer_mode: cc_panes_core::models::TerminalBufferMode::Normal,
        delta_geometry: None,
        delta_resizes: Vec::new(),
    }
}

#[test]
fn wrapped_legacy_snapshot_uses_the_replay_baseline_without_emitting_zero_seq() {
    let mut state = SessionBridgeState {
        last_snapshot: "old".into(),
        ..Default::default()
    };
    let mut poll = |text: &str| state.recover(recovery(0, 0, text));
    assert_eq!(
        poll("old suffix"),
        (CursorDelta::Data(" suffix".into()), None, None)
    );
    assert_eq!(poll("old suffix"), (CursorDelta::Unchanged, None, None));
    // A rolling window breaks the prefix. The new baseline must stick even on mismatch.
    assert_eq!(poll("suffix tail"), (CursorDelta::Resync, None, None));
    assert_eq!(poll("suffix tail"), (CursorDelta::Unchanged, None, None));
    assert_eq!(
        poll("suffix tail!"),
        (CursorDelta::Data("!".into()), None, None)
    );
    assert!(!state.legacy_snapshots);
    assert_eq!(
        state.recover(recovery(3, 0, "")),
        (CursorDelta::Resync, Some(0), None)
    );
    assert_eq!(
        state.recover(recovery(3, 1, "x")),
        (CursorDelta::Data("x".into()), Some(1), None)
    );
}

#[test]
fn unsequenced_stream_to_legacy_poll_resyncs_once_instead_of_duplicating_output() {
    let mut state = SessionBridgeState::default();
    assert_eq!(
        state.stream_output(None, "visible".into(), None),
        CursorDelta::Data("visible".into())
    );
    assert_eq!(
        state.recover(recovery(0, 0, "visible plus")).0,
        CursorDelta::Resync
    );
    assert_eq!(
        state.apply_snapshot_delta("visible plus".into()),
        CursorDelta::Unchanged
    );
    assert_eq!(
        state.apply_snapshot_delta("visible plus more".into()),
        CursorDelta::Data(" more".into())
    );
}

fn grid(cols: u16) -> TerminalGeometry {
    TerminalGeometry { cols, rows: 24 }
}

fn resize(offset: u64, cols: u16) -> cc_panes_core::models::TerminalDeltaResize {
    cc_panes_core::models::TerminalDeltaResize {
        offset,
        cols,
        rows: 24,
    }
}

#[test]
fn poll_uses_utf16_resize_offsets_and_byte_sequences_for_the_new_suffix() {
    let mut state = SessionBridgeState::default();
    state.stream_output(Some(7), "中🙂".into(), Some(grid(80)));
    let mut snap = recovery(1, 9, "中🙂ab");
    snap.delta_geometry = Some(grid(80));
    // Three UTF-16 units (seven UTF-8 bytes) have already been displayed.
    snap.delta_resizes = vec![resize(1, 90), resize(3, 120)];
    assert_eq!(
        state.recover(snap.clone()),
        (CursorDelta::Data("ab".into()), Some(9), Some(grid(120)))
    );
    // An overlapping WebSocket frame cannot undo the newer geometry.
    assert_eq!(
        state.stream_output(Some(8), "a".into(), Some(grid(90))),
        CursorDelta::Unchanged
    );
    assert_eq!(state.recover(snap).0, CursorDelta::Unchanged);
}

#[test]
fn resize_within_or_after_missed_output_requests_one_ordered_replay() {
    for offset in [4, 5] {
        let mut state = SessionBridgeState::default();
        state.stream_output(Some(7), "中🙂".into(), Some(grid(80)));
        let mut snap = recovery(1, 9, "中🙂ab");
        snap.delta_geometry = Some(grid(80));
        snap.delta_resizes = vec![resize(3, 100), resize(offset, 120)];
        assert_eq!(state.recover(snap.clone()).0, CursorDelta::Resync);
        assert_eq!(state.recover(snap.clone()).0, CursorDelta::Unchanged);
        snap.delta.push('c');
        snap.end_seq += 1;
        assert_eq!(
            state.recover(snap),
            (CursorDelta::Data("c".into()), Some(10), Some(grid(120)))
        );
    }
}

#[test]
fn resize_without_new_bytes_recovers_once_even_if_the_cursor_is_unchanged() {
    let mut state = SessionBridgeState::default();
    let mut snap = recovery(7, 3, "abc");
    snap.delta_geometry = Some(grid(80));
    assert_eq!(state.recover(snap.clone()).0, CursorDelta::Resync);
    assert_eq!(state.recover(snap.clone()).0, CursorDelta::Unchanged);
    snap.delta_resizes.push(resize(3, 100));
    assert_eq!(state.recover(snap.clone()).0, CursorDelta::Resync);
    assert_eq!(state.recover(snap).0, CursorDelta::Unchanged);
}

#[test]
fn same_status_payload_detects_relevant_changes() {
    let first = status("s1", SessionStatus::Active, 10);
    let same = status("s1", SessionStatus::Active, 10);
    let changed = status("s1", SessionStatus::Exited, 11);
    let mut changed_exit_code = changed.clone();
    changed_exit_code.updated_at = first.updated_at;
    changed_exit_code.last_output_at = first.last_output_at;
    changed_exit_code.status = first.status;
    changed_exit_code.exit_code = Some(7);

    assert!(same_status_payload(&first, &same));
    assert!(!same_status_payload(&first, &changed));
    assert!(!same_status_payload(&first, &changed_exit_code));

    // 0.12.22：资源策略结果变了也必须算变化（三态切换只改这一字段）
    let mut changed_policy = status("s", SessionStatus::Idle, 1);
    changed_policy.resource_policy = Some(
        cc_panes_core::models::ResourcePolicyStatus::unsupported("daemon too old"),
    );
    assert!(!same_status_payload(&first, &changed_policy));

    // W5：越线 → 回落只改 job_memory_warning；runtime_kind 同理
    let mut warned = first.clone();
    warned.job_memory_warning = Some(cc_panes_core::models::JobMemoryWarning {
        bytes: 2,
        limit_bytes: 1,
        at: 3,
    });
    assert!(!same_status_payload(&first, &warned));
    let mut kinded = first.clone();
    kinded.runtime_kind = Some("wsl".to_string());
    assert!(!same_status_payload(&first, &kinded));
    let mut distro = first.clone();
    distro.wsl_distro = Some("Ubuntu".to_string());
    assert!(!same_status_payload(&first, &distro));
    // W8：排队位次变化（2/4 → 1/3）也必须算变化
    let mut queued = status("s1", SessionStatus::Active, 10);
    queued.heavy_queue = Some(cc_panes_core::services::HeavyQueueStatus {
        position: 2,
        total: 4,
    });
    let mut moved = queued.clone();
    moved.heavy_queue = Some(cc_panes_core::services::HeavyQueueStatus {
        position: 1,
        total: 3,
    });
    assert!(!same_status_payload(&first, &queued));
    assert!(!same_status_payload(&queued, &moved));
    assert!(same_status_payload(&queued, &queued.clone()));
}

/// daemon/app 版本偏斜：0.12.21 的 daemon 发来的状态 payload 没有 oscProgress /
/// resourcePolicy，新 app 必须照常反序列化；反过来新字段序列化为 camelCase。
#[test]
fn pre_0_12_22_status_payload_still_deserializes() {
    let legacy = r#"{"sessionId":"s1","status":"idle","lastOutputAt":1,"pid":42,"updatedAt":2}"#;
    let parsed: SessionStatusInfo = serde_json::from_str(legacy).expect("legacy payload");
    assert_eq!(parsed.session_id, "s1");
    assert!(parsed.osc_progress.is_none());
    assert!(parsed.resource_policy.is_none());
    assert!(parsed.job_memory_warning.is_none());
    assert!(parsed.runtime_kind.is_none());
    assert!(parsed.wsl_distro.is_none());
    assert!(parsed.heavy_queue.is_none());

    let mut current = status("s1", SessionStatus::Idle, 2);
    current.heavy_queue = Some(cc_panes_core::services::HeavyQueueStatus {
        position: 2,
        total: 4,
    });
    current.resource_policy = Some(cc_panes_core::models::ResourcePolicyStatus::unsupported(
        "daemon too old",
    ));
    let json = serde_json::to_value(&current).expect("serialize");
    assert_eq!(json["resourcePolicy"]["outcome"], "unsupported");
    assert_eq!(json["resourcePolicy"]["reason"], "daemon too old");
    assert_eq!(json["heavyQueue"]["position"], 2);
    assert_eq!(json["heavyQueue"]["total"], 4);
    assert!(
        json.get("jobMemoryWarning").is_none(),
        "None must not serialize"
    );
    current.job_memory_warning = Some(cc_panes_core::models::JobMemoryWarning {
        bytes: 5,
        limit_bytes: 4,
        at: 6,
    });
    current.runtime_kind = Some("wsl".to_string());
    current.wsl_distro = Some("Ubuntu".to_string());
    let json = serde_json::to_value(&current).expect("serialize");
    assert_eq!(json["jobMemoryWarning"]["limitBytes"], 4);
    assert_eq!(json["runtimeKind"], "wsl");
    assert_eq!(json["wslDistro"], "Ubuntu");
    // 往回：新 payload 给旧 app（忽略未知字段）——由 serde 默认行为保证，这里只确认字段名稳定。
    assert!(json.get("oscProgress").is_none());
}

#[test]
fn hook_exited_for_present_session_is_not_process_exit_evidence() {
    let exited = status("s1", SessionStatus::Exited, 10);

    assert_eq!(
        poll_status_from_session_presence(Some(&exited)),
        PollStatus::Continue
    );
    assert_eq!(poll_status_from_session_presence(None), PollStatus::Done);
}

#[test]
fn daemon_stream_message_parses_output_and_exit_payloads() {
    match serde_json::from_str::<DaemonStreamMessage>(r#"{"type":"output","data":"ready"}"#)
        .expect("output message")
    {
        DaemonStreamMessage::Output {
            data,
            end_seq,
            geometry,
        } => {
            assert_eq!(data, "ready");
            assert_eq!(end_seq, None, "旧 daemon 不发 endSeq，必须解析为 None");
            assert_eq!(geometry, None, "旧 daemon 不发 geometry，必须解析为 None");
        }
        other => panic!("unexpected message: {other:?}"),
    }

    match serde_json::from_str::<DaemonStreamMessage>(
        r#"{"type":"output","data":"ready","endSeq":42}"#,
    )
    .expect("output message with seq")
    {
        DaemonStreamMessage::Output { end_seq, .. } => assert_eq!(end_seq, Some(42)),
        other => panic!("unexpected message: {other:?}"),
    }

    // PTY resize 后第一批输出带 geometry：桥必须保留并转发给 webview（星标镜像跟随 PTY 网格）。
    match serde_json::from_str::<DaemonStreamMessage>(
        r#"{"type":"output","data":"x","endSeq":7,"geometry":{"cols":200,"rows":50}}"#,
    )
    .expect("output message with geometry")
    {
        DaemonStreamMessage::Output { geometry, .. } => assert_eq!(
            geometry,
            Some(TerminalGeometry {
                cols: 200,
                rows: 50
            })
        ),
        other => panic!("unexpected message: {other:?}"),
    }

    match serde_json::from_str::<DaemonStreamMessage>(r#"{"type":"exit","exitCode":7}"#)
        .expect("exit message")
    {
        DaemonStreamMessage::Exit { exit_code } => assert_eq!(exit_code, 7),
        other => panic!("unexpected message: {other:?}"),
    }
}

/// desync 契约（daemon 输出队列溢出跳段）必须被识别为专用变体，
/// 不能落进 Unknown 静默忽略——那会让缺口后的增量输出直接花屏。
#[test]
fn daemon_stream_message_parses_desync_marker() {
    match serde_json::from_str::<DaemonStreamMessage>(r#"{"type":"desync"}"#)
        .expect("desync message")
    {
        DaemonStreamMessage::Desync => {}
        other => panic!("unexpected message: {other:?}"),
    }
}

fn text_frame(payload: &str) -> WsMessage {
    WsMessage::Text(payload.into())
}

/// 竞态回归：状态轮询判定会话消失时，队列里的 killed/reason 不能因 socket drop 丢失。
#[tokio::test]
async fn drain_delivers_queued_killed_before_bridge_exits() {
    let mut stream = futures_util::stream::iter(vec![
        Ok(text_frame(r#"{"type":"output","data":"bye"}"#)),
        Ok(text_frame(r#"{"type":"killed","reason":"mcp"}"#)),
        Ok(text_frame(r#"{"type":"output","data":"never read"}"#)),
    ]);

    let mut seen = Vec::new();
    let terminated = drain_ready_messages_with(&mut stream, Duration::ZERO, |text| {
        seen.push(text.to_string());
        Ok(matches!(
            serde_json::from_str::<DaemonStreamMessage>(text)?,
            DaemonStreamMessage::Killed { .. }
        ))
    })
    .await
    .expect("drain must succeed");

    assert!(
        terminated,
        "读到 killed 后应返回 true，调用方据此跳过静默 -1"
    );
    assert_eq!(seen.len(), 2, "killed 之后的消息不再消费");
    assert!(seen[1].contains(r#""reason":"mcp""#), "reason 必须完整送达");
}

/// 完整回归：hook Exited 只改变 CLI 状态，daemon session 仍存在时桥接必须继续；
/// 随后的 backend kill 要消费 killed 帧并构造前端 session-killed 事件载荷。
#[tokio::test]
async fn hook_exited_session_stays_bridged_until_killed_event_is_forwarded() {
    let exited = status("s-hook-exited", SessionStatus::Exited, 10);
    assert_eq!(
        poll_status_from_session_presence(Some(&exited)),
        PollStatus::Continue
    );

    let mut stream =
        futures_util::stream::iter(vec![Ok(text_frame(r#"{"type":"killed","reason":"mcp"}"#))]);
    let mut forwarded = Vec::new();
    let terminated = drain_ready_messages_with(&mut stream, Duration::ZERO, |text| {
        let message = serde_json::from_str::<DaemonStreamMessage>(text)?;
        if let DaemonStreamMessage::Killed { reason } = message {
            forwarded.push((
                EV::SESSION_KILLED,
                session_killed_event_payload("s-hook-exited", reason.as_deref()),
            ));
            return Ok(true);
        }
        Ok(false)
    })
    .await
    .expect("killed frame must be consumed");

    assert!(terminated, "killed 帧应结束会话桥接");
    assert_eq!(
        forwarded,
        vec![(
            EV::SESSION_KILLED,
            serde_json::json!({
                "sessionId": "s-hook-exited",
                "reason": "mcp",
            }),
        )]
    );
}

#[tokio::test]
async fn drain_returns_false_when_no_terminal_message_is_queued() {
    let mut stream =
        futures_util::stream::iter(vec![Ok(text_frame(r#"{"type":"output","data":"alive"}"#))]);

    let terminated = drain_ready_messages_with(&mut stream, Duration::ZERO, |_| Ok(false))
        .await
        .expect("drain must succeed");

    assert!(!terminated, "没有终止性消息时应交回调用方按原逻辑处理");
}

#[tokio::test]
async fn drain_stops_at_close_frame_without_consuming_rest() {
    let mut stream = futures_util::stream::iter(vec![
        Ok(WsMessage::Close(None)),
        Ok(text_frame(r#"{"type":"killed","reason":"mcp"}"#)),
    ]);

    let mut seen = 0usize;
    let terminated = drain_ready_messages_with(&mut stream, Duration::ZERO, |_| {
        seen += 1;
        Ok(true)
    })
    .await
    .expect("drain must succeed");

    assert!(!terminated);
    assert_eq!(seen, 0, "close 帧后不再处理消息，走调用方原有 -1 路径");
}

#[test]
fn daemon_stream_message_parses_killed_and_tolerates_unknown_type() {
    match serde_json::from_str::<DaemonStreamMessage>(
        r#"{"type":"killed","reason":"orphan-reclaim"}"#,
    )
    .expect("killed message")
    {
        DaemonStreamMessage::Killed { reason } => {
            assert_eq!(reason.as_deref(), Some("orphan-reclaim"))
        }
        other => panic!("unexpected message: {other:?}"),
    }

    match serde_json::from_str::<DaemonStreamMessage>(r#"{"type":"future-thing","x":1}"#)
        .expect("unknown message must not fail")
    {
        DaemonStreamMessage::Unknown => {}
        other => panic!("unexpected message: {other:?}"),
    }
}

/// 带令牌的 URL 不能跨重连复用：设备换地址后，下一次尝试必须用新解析出的地址。
#[tokio::test]
async fn every_connect_attempt_resolves_the_stream_address_again() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let live = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let _stream = tokio_tungstenite::accept_async(socket).await.unwrap();
        std::future::pending::<()>().await;
    });
    let attempts = Arc::new(AtomicUsize::new(0));
    let seen = attempts.clone();
    let connected = connect_with_retry(
        ConnectRetryPolicy::default(),
        BridgeTelemetry::new(1),
        move || {
            let (seen, live) = (seen.clone(), live.clone());
            // 第一次解析不到地址（设备离线），第二次拿到新地址。
            connect_resolved(move || (seen.fetch_add(1, Ordering::SeqCst) > 0).then_some(live))
        },
    )
    .await;
    assert!(connected.is_ok());
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}
