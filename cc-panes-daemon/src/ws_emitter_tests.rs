use super::*;
use cc_panes_core::services::boundary_events::{BoundaryChannel, EventOrigin, BOUNDARY_EVENTS};

/// **契约守卫**：表里每个事件都必须真的被投递出去。
///
/// 这条测试存在的理由是 docs/45 那类事故：resume id 事件掉进 `emit` 的
/// `_ => {}`，跨进程静默丢失，表现为「功能还在、就是没数据」，且不可自愈。
/// 逐事件正例测试挡不住这个——新加的事件没人给它写正例。
///
/// 做法：对表中每个事件真跑一次 emit，断言至少有一条消息落到某个通道。
/// 落进 `_ => {}` 的事件不会产生任何投递，这里就会挂。
#[test]
fn every_boundary_event_has_a_non_default_branch() {
    for event in BOUNDARY_EVENTS {
        // 只有经 emit 进来的事件才可能落进 `_ => {}`。emitter 自生成的
        // desync 与独立入口的 notifier 各有自己的测试。
        if event.origin != EventOrigin::Emit {
            continue;
        }

        let emitter = WsEmitter::new();
        let mut session_rx = emitter.subscribe("guard-session");
        let mut control_rx = emitter.subscribe_control();

        emitter
            .emit(
                event.name,
                serde_json::json!({
                    "sessionId": "guard-session",
                    "data": "x",
                    "exitCode": 0,
                    "resumeId": "r-1",
                    "message": "m",
                }),
            )
            .expect("boundary event should be accepted");

        let delivered_session = session_rx.try_recv().is_ok();
        let delivered_control = control_rx.try_recv().is_ok();

        assert!(
            delivered_session || delivered_control,
            "事件 `{}` 没有任何投递——它多半落进了 emit 的 `_ => {{}}`。
                 契约表登记了它必须跨界（通道 {:?}），请在 emit 里补分支；
                 若它确实不该跨界，请从 boundary_events.rs 的表里删掉。",
            event.name,
            event.channel,
        );

        // 通道也要对得上：control 类事件跑到 session WS 上，多客户端场景
        // 下会因订阅者不存在而丢失。
        match event.channel {
            BoundaryChannel::Control => assert!(
                delivered_control,
                "事件 `{}` 契约上走 control，实际没投到 control",
                event.name
            ),
            BoundaryChannel::SessionWs => assert!(
                delivered_session,
                "事件 `{}` 契约上走 per-session WS，实际没投到",
                event.name
            ),
            // 兜底类：优先 session，投不进才 control。有订阅者时应落 session。
            BoundaryChannel::SessionWsWithControlFallback => assert!(
                delivered_session,
                "事件 `{}` 有订阅者时应落 per-session WS",
                event.name
            ),
        }
    }
}

// ===== 隐藏零投递闸门 =====

#[test]
fn hidden_connection_stops_receiving_output_but_others_keep_streaming() {
    let emitter = WsEmitter::new();
    let mut desktop = emitter.subscribe_with_connection("s1", Some("ctl-desktop".into()));
    let mut mobile = emitter.subscribe_with_connection("s1", Some("ctl-mobile".into()));

    // 桌面把这个标签切到后台
    emitter.set_hidden_sessions("ctl-desktop", &["s1".to_string()]);
    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "s1", "data": "hello" }),
        )
        .expect("terminal output should be accepted");

    assert!(
        desktop.try_recv().is_err(),
        "隐藏的连接不该收到输出（源头断流）"
    );
    assert!(
        mobile.try_recv().is_ok(),
        "**别的客户端必须照常收流**——daemon 是多客户端共享的，             桌面切后台不能掐断手机端正在看的同一个会话"
    );
}

#[test]
fn unhide_sends_desync_when_data_was_actually_dropped() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));

    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    // 唯一订阅者隐藏 → 没有任何投递 → emit 必须 Err（B-5：不计 in-flight）。
    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "s1", "data": "missed" }),
        )
        .expect_err("hidden-only drop must report undelivered");
    emitter.set_hidden_sessions("ctl-1", &[]);

    let msg = rx.try_recv().expect("unhide 后应收到 desync");
    assert!(msg.contains("desync"), "期望 desync，实得 {msg}");
}

#[test]
fn unhide_without_dropped_data_does_not_send_desync() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));

    // 隐藏期间没有任何输出 → 画面没缺口 → 不该让客户端白重建一次
    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    emitter.set_hidden_sessions("ctl-1", &[]);

    assert!(rx.try_recv().is_err(), "没丢数据就不该发 desync");
}

#[test]
fn re_hiding_does_not_clear_pending_drop_marker() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));

    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "s1", "data": "missed" }),
        )
        .expect_err("hidden-only drop must report undelivered");
    // 隐藏 → 再次声明隐藏（前端重复上报）：待补的 desync 不能被抹掉
    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    emitter.set_hidden_sessions("ctl-1", &[]);

    let msg = rx.try_recv().expect("重复标记隐藏后，unhide 仍应补 desync");
    assert!(msg.contains("desync"));
}

#[test]
fn exit_still_delivered_while_hidden() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));

    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    emitter
        .emit(
            EV::TERMINAL_EXIT,
            serde_json::json!({ "sessionId": "s1", "exitCode": 0 }),
        )
        .expect("terminal exit should be accepted");

    // 闸门只掐可丢的输出。exit 决定标签生死，丢了会让前端永远显示
    // 一个已经死掉的「运行中」会话。
    let msg = rx.try_recv().expect("exit 在隐藏期也必须送达");
    assert!(msg.contains("exit"), "期望 exit，实得 {msg}");
}

#[test]
fn clearing_connection_releases_hidden_marks() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));

    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    emitter.clear_connection_hidden("ctl-1");

    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "s1", "data": "after-reconnect" }),
        )
        .expect("terminal output after reconnect should be accepted");

    // 不清的话重连后的新订阅会被旧标记压住 → 永久收不到输出且零报错
    assert!(rx.try_recv().is_ok(), "连接清理后应恢复投递");
}

#[test]
fn hidden_marks_are_per_connection_not_per_session() {
    let emitter = WsEmitter::new();
    let mut a = emitter.subscribe_with_connection("s1", Some("ctl-a".into()));
    let mut b = emitter.subscribe_with_connection("s2", Some("ctl-a".into()));
    let mut c = emitter.subscribe_with_connection("s1", Some("ctl-b".into()));

    // 同一连接只隐藏 s1
    emitter.set_hidden_sessions("ctl-a", &["s1".to_string()]);
    for sid in ["s1", "s2"] {
        emitter
            .emit(
                EV::TERMINAL_OUTPUT,
                serde_json::json!({ "sessionId": sid, "data": "x" }),
            )
            .expect("per-connection terminal output should be accepted");
    }

    assert!(a.try_recv().is_err(), "ctl-a 的 s1 应断流");
    assert!(b.try_recv().is_ok(), "ctl-a 的 s2 不受影响");
    assert!(c.try_recv().is_ok(), "ctl-b 的 s1 不受影响");
}

/// endSeq 必须透传到 per-session WS 输出帧；缺失时不发字段（旧路径兼容）。
#[test]
fn output_end_seq_is_forwarded_when_present_and_omitted_when_absent() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "session-1", "data": "x", "endSeq": 42 }),
        )
        .expect("output emit with seq");
    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({ "sessionId": "session-1", "data": "y" }),
        )
        .expect("output emit without seq");

    let with_seq: serde_json::Value =
        serde_json::from_str(&rx.try_recv().expect("seq message")).expect("json");
    assert_eq!(
        with_seq,
        serde_json::json!({"type":"output","data":"x","endSeq":42})
    );
    let without_seq: serde_json::Value =
        serde_json::from_str(&rx.try_recv().expect("no-seq message")).expect("json");
    assert_eq!(without_seq, serde_json::json!({"type":"output","data":"y"}));
}

/// resize 后第一批输出带的 PTY 网格必须透传（镜像客户端据此换网格）。
#[test]
fn output_geometry_is_forwarded_when_present() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");
    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({
                "sessionId": "session-1",
                "data": "x",
                "geometry": {"cols": 200, "rows": 50},
            }),
        )
        .expect("output emit with geometry");
    let message: serde_json::Value =
        serde_json::from_str(&rx.try_recv().expect("message")).expect("json");
    assert_eq!(
        message,
        serde_json::json!({"type":"output","data":"x","geometry":{"cols":200,"rows":50}})
    );
}

/// 补拍请求走 control 的独立入口（DedicatedApi），同样不能静默丢。
#[test]
fn checkpoint_request_reaches_control_channel() {
    let emitter = WsEmitter::new();
    let mut control = emitter.subscribe_control();
    let mut session = emitter.subscribe("session-1");

    emitter.publish_checkpoint_request("session-1");

    let message = control.try_recv().expect("control message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message).expect("json"),
        serde_json::json!({ "type": "checkpointRequest", "sessionId": "session-1" })
    );
    assert!(
        session.try_recv().is_err(),
        "checkpoint request must not enter the per-session mirror stream"
    );
}

#[test]
fn publishes_terminal_output_and_exit_to_session_subscribers() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    emitter
        .emit(
            EV::TERMINAL_OUTPUT,
            serde_json::json!({
                "sessionId": "session-1",
                "data": "ready",
            }),
        )
        .expect("output emit");
    emitter
        .emit(
            EV::TERMINAL_EXIT,
            serde_json::json!({
                "sessionId": "session-1",
                "exitCode": 7,
            }),
        )
        .expect("exit emit");

    let output = rx.try_recv().expect("output message");
    let exit = rx.try_recv().expect("exit message");

    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&output).expect("output json"),
        serde_json::json!({"type":"output","data":"ready"})
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&exit).expect("exit json"),
        serde_json::json!({"type":"exit","exitCode":7})
    );
}

/// resume id 必须走 control：它不属于任何一条会话镜像流，且要在会话还没有
/// 任何 WS 订阅者时（刚 create 完、前端尚未 attach）就能送达桌面。
#[test]
fn publishes_resume_id_detected_to_control_channel() {
    let emitter = WsEmitter::new();
    let mut control = emitter.subscribe_control();
    let mut session = emitter.subscribe("session-1");

    let payload = serde_json::json!({
        "sessionId": "session-1",
        "resumeSessionId": "resume-1",
        "source": "issued",
        "cliTool": "claude",
    });
    emitter
        .emit(EV::TERMINAL_RESUME_ID_DETECTED, payload.clone())
        .expect("resume emit");

    let message = control.try_recv().expect("control message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message).expect("control json"),
        serde_json::json!({ "type": "resumeIdDetected", "payload": payload })
    );
    assert!(
        session.try_recv().is_err(),
        "resume id must not be pushed into the per-session mirror stream"
    );
}

/// profileMismatch 载荷里没有 sessionId——守卫放在告警处理之前就会整条吞掉。
#[test]
fn publishes_launch_warning_without_session_id_to_control_channel() {
    let emitter = WsEmitter::new();
    let mut control = emitter.subscribe_control();

    let payload = serde_json::json!({
        "kind": "profileMismatch",
        "launchId": "proj-1",
        "cliTool": "codex",
        "cliMismatch": true,
    });
    emitter
        .emit(EV::TERMINAL_LAUNCH_WARNING, payload.clone())
        .expect("warning emit");

    let message = control.try_recv().expect("control message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message).expect("control json"),
        serde_json::json!({ "type": "launchWarning", "payload": payload })
    );
}

/// control 无订阅者时消息直接丢——身份事件必须另有留存，否则 app 启动窗口期
/// 建的会话（恢复流程恰在此时批量建会话）永远拿不到 resume id。
#[test]
fn identity_events_are_retained_even_without_subscribers() {
    let emitter = WsEmitter::new();
    let payload = serde_json::json!({
        "sessionId": "session-1",
        "resumeSessionId": "resume-1",
        "source": "issued",
    });
    emitter
        .emit(EV::TERMINAL_RESUME_ID_DETECTED, payload.clone())
        .expect("resume emit");

    assert_eq!(emitter.identity_snapshot(), vec![payload]);
    assert_eq!(
        emitter.issued_resume_id("session-1").as_deref(),
        Some("resume-1")
    );
    assert_eq!(emitter.issued_resume_id("session-2"), None);
}

#[test]
fn identity_events_keep_one_entry_per_session() {
    let emitter = WsEmitter::new();
    for resume in ["resume-1", "resume-2"] {
        emitter
            .emit(
                EV::TERMINAL_RESUME_ID_DETECTED,
                serde_json::json!({
                    "sessionId": "session-1",
                    "resumeSessionId": resume,
                    "source": "issued",
                }),
            )
            .expect("resume emit");
    }

    let snapshot = emitter.identity_snapshot();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0]["resumeSessionId"], "resume-2");
}

/// outbox ack：ack 一致的条目移除；ack 在途时换了 id 的会话必须存活。
#[test]
fn identity_ack_removes_matching_and_keeps_newer_binding() {
    let emitter = WsEmitter::new();
    for (session, resume) in [("session-1", "resume-1"), ("session-2", "resume-2")] {
        emitter
            .emit(
                EV::TERMINAL_RESUME_ID_DETECTED,
                serde_json::json!({
                    "sessionId": session,
                    "resumeSessionId": resume,
                    "source": "issued",
                }),
            )
            .expect("resume emit");
    }

    // session-2 在 ack 发出后又换了 id（更新的绑定），旧 ack 不得删掉它。
    emitter
        .emit(
            EV::TERMINAL_RESUME_ID_DETECTED,
            serde_json::json!({
                "sessionId": "session-2",
                "resumeSessionId": "resume-2-newer",
                "source": "issued",
            }),
        )
        .expect("resume emit");

    emitter.ack_identity_events(&[
        ("session-1".to_string(), "resume-1".to_string()),
        ("session-2".to_string(), "resume-2".to_string()),
    ]);

    let snapshot = emitter.identity_snapshot();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0]["sessionId"], "session-2");
    assert_eq!(snapshot[0]["resumeSessionId"], "resume-2-newer");

    // 未知键的 ack 是 no-op（自愈路径可能重复 ack）。
    emitter.ack_identity_events(&[("session-9".to_string(), "resume-9".to_string())]);
    assert_eq!(emitter.identity_snapshot().len(), 1);
}

#[test]
fn identity_events_are_bounded() {
    let emitter = WsEmitter::new();
    for index in 0..(MAX_RETAINED_IDENTITY_EVENTS + 10) {
        emitter
            .emit(
                EV::TERMINAL_RESUME_ID_DETECTED,
                serde_json::json!({
                    "sessionId": format!("session-{index}"),
                    "resumeSessionId": "resume",
                    "source": "issued",
                }),
            )
            .expect("resume emit");
    }

    let snapshot = emitter.identity_snapshot();
    assert_eq!(snapshot.len(), MAX_RETAINED_IDENTITY_EVENTS);
    // 淘汰最旧的：最早那批不该还在。
    assert_eq!(snapshot[0]["sessionId"], "session-10");
}

#[test]
fn notifier_events_go_to_control_channel() {
    let emitter = WsEmitter::new();
    let mut control = emitter.subscribe_control();

    emitter.publish_notifier_event("sessionExited", "session-1", Some(2));

    let message = control.try_recv().expect("control message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message).expect("control json"),
        serde_json::json!({
            "type": "notifier",
            "event": "sessionExited",
            "sessionId": "session-1",
            "exitCode": 2,
        })
    );
}

#[test]
fn publishes_session_killed_with_reason_to_subscribers() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    emitter
        .emit(
            EV::SESSION_KILLED,
            serde_json::json!({
                "sessionId": "session-1",
                "reason": "orphan-reclaim",
            }),
        )
        .expect("killed emit");

    let killed = rx.try_recv().expect("killed message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&killed).expect("killed json"),
        serde_json::json!({"type":"killed","reason":"orphan-reclaim"})
    );
}

#[test]
fn session_killed_without_reason_defaults_to_unknown() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    emitter
        .emit(
            EV::SESSION_KILLED,
            serde_json::json!({ "sessionId": "session-1" }),
        )
        .expect("killed emit");

    let killed = rx.try_recv().expect("killed message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&killed).expect("killed json"),
        serde_json::json!({"type":"killed","reason":"unknown"})
    );
}

#[test]
fn publishes_session_killed_to_control_when_session_has_no_subscribers() {
    let emitter = WsEmitter::new();
    let mut control_rx = emitter.subscribe_control();

    emitter
        .emit(
            EV::SESSION_KILLED,
            serde_json::json!({
                "sessionId": "session-without-bridge",
                "reason": "mcp",
            }),
        )
        .expect("killed emit");

    let killed = control_rx.try_recv().expect("control killed message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&killed).expect("control killed json"),
        serde_json::json!({
            "type": "sessionKilled",
            "sessionId": "session-without-bridge",
            "reason": "mcp",
        })
    );
}

/// 不断言 emit 结果：B-5 记账诚实化后，未投出去的输出（隐藏/无订阅者/
/// 队列满）emit 返回 Err 是**正确行为**。各测试自行断言收到了什么。
fn emit_output(emitter: &WsEmitter, session_id: &str, data: &str) {
    let _ = emitter.emit(
        EV::TERMINAL_OUTPUT,
        serde_json::json!({ "sessionId": session_id, "data": data }),
    );
}

/// **B-1 根因回归**：投递失败必须对上游可见。此前 emit 对 terminal-output
/// 无条件 Ok，合批线程照记 in-flight，而被丢字节的 ACK 永不会来——
/// 「看过一眼再隐藏」的会话水位单调涨过 HIGH，生产者暂停闸门把 reader
/// 限速成每个 failsafe 周期放一轮，后台 agent 被 PTY 内核缓冲写阻塞。
#[test]
fn undelivered_output_returns_err_so_flow_accounting_skips_it() {
    // 无订阅者：Err。
    let emitter = WsEmitter::new();
    assert!(
        emitter
            .emit(
                EV::TERMINAL_OUTPUT,
                serde_json::json!({ "sessionId": "nobody", "data": "x" }),
            )
            .is_err(),
        "无订阅者的输出没发出去，不能报成已发送"
    );

    // 唯一订阅者隐藏：Err（数据留在 ReplayBuffer，unhide 走 desync 重建）。
    let mut hidden_rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));
    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    assert!(
        emitter
            .emit(
                EV::TERMINAL_OUTPUT,
                serde_json::json!({ "sessionId": "s1", "data": "x" }),
            )
            .is_err(),
        "隐藏闸门丢弃的输出不能报成已发送"
    );
    assert!(hidden_rx.try_recv().is_err());

    // 任一连接收下即 Ok（手机可见 + 桌面隐藏的多客户端场景）。
    let mut visible_rx = emitter.subscribe_with_connection("s1", Some("ctl-2".into()));
    assert!(
        emitter
            .emit(
                EV::TERMINAL_OUTPUT,
                serde_json::json!({ "sessionId": "s1", "data": "y" }),
            )
            .is_ok(),
        "至少一个连接收下就算已发送（该连接会 ACK）"
    );
    assert!(visible_rx.try_recv().is_ok());
}

/// **B-1 伴生回归（docs/45 形态）**：reader 线程经 emit 发的 desync
/// （Stage 4 ack 静默看门狗、合批通道溢出）必须真的到达订阅者——
/// 0.12.7 时它落在 `_ => {}`，daemon 模式下两处补救全部静默失效。
#[test]
fn desync_emit_reaches_session_subscribers() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("s1");

    emitter
        .emit(
            EV::TERMINAL_DESYNC,
            serde_json::json!({ "sessionId": "s1" }),
        )
        .expect("desync emit");

    let msg = rx.try_recv().expect("desync 必须送达");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&msg).expect("json"),
        serde_json::json!({"type":"desync"})
    );
}

/// desync 是 MustDeliver：队列满时不能丢，闩住 desynced 由排空机制补插。
#[test]
fn desync_emit_latches_when_queue_full_and_arrives_after_drain() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("s1");

    for index in 0..SESSION_CHANNEL_CAPACITY {
        emit_output(&emitter, "s1", &format!("chunk-{index}"));
    }
    emitter
        .emit(
            EV::TERMINAL_DESYNC,
            serde_json::json!({ "sessionId": "s1" }),
        )
        .expect("desync emit");

    // 排空积压后，下一条输出投递前必须先补插 desync。
    let mut drained = 0;
    while drained < SESSION_CHANNEL_CAPACITY && rx.try_recv().is_ok() {
        drained += 1;
    }
    emit_output(&emitter, "s1", "after-drain");
    let first = rx.try_recv().expect("marker");
    assert!(first.contains("\"desync\""), "期望 desync，实得 {first}");
    let second = rx.try_recv().expect("resumed output");
    assert!(second.contains("after-drain"));
}

/// 隐藏连接收到 emit 源的 desync：不插实时消息（它不收流），
/// 走 unhide 的既有补发路径。
#[test]
fn desync_emit_marks_hidden_connection_for_unhide_replay() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe_with_connection("s1", Some("ctl-1".into()));

    emitter.set_hidden_sessions("ctl-1", &["s1".to_string()]);
    emitter
        .emit(
            EV::TERMINAL_DESYNC,
            serde_json::json!({ "sessionId": "s1" }),
        )
        .expect("desync emit");
    assert!(rx.try_recv().is_err(), "隐藏期不该收到任何实时消息");

    emitter.set_hidden_sessions("ctl-1", &[]);
    let msg = rx.try_recv().expect("unhide 后必须补发 desync");
    assert!(msg.contains("\"desync\""));
}

/// 队列溢出必须不阻塞、不无界堆积；排空后第一条新消息前插入 desync 标记，
/// 客户端据此走 snapshot 重放——绝不掐 VT 流中段。
#[test]
fn output_overflow_drops_then_resyncs_with_marker_after_drain() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    for index in 0..(SESSION_CHANNEL_CAPACITY + 20) {
        emit_output(&emitter, "session-1", &format!("chunk-{index}"));
    }

    let mut received = 0;
    while rx.try_recv().is_ok() {
        received += 1;
    }
    assert_eq!(
        received, SESSION_CHANNEL_CAPACITY,
        "溢出部分必须被丢弃而非积压"
    );

    emit_output(&emitter, "session-1", "after-drain");
    let first = rx.try_recv().expect("desync marker");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first).expect("marker json"),
        serde_json::json!({"type":"desync"})
    );
    let second = rx.try_recv().expect("resumed output");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&second).expect("output json"),
        serde_json::json!({"type":"output","data":"after-drain"})
    );
}

/// desynced 期间的普通输出整段跳过（不产生部分 VT 流）。
#[test]
fn outputs_are_skipped_entirely_while_desynced() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    for index in 0..(SESSION_CHANNEL_CAPACITY + 5) {
        emit_output(&emitter, "session-1", &format!("chunk-{index}"));
    }
    // 只腾出一格：desync 标记占掉它，随后的输出仍进不去、继续跳过。
    rx.try_recv().expect("drain one");
    emit_output(&emitter, "session-1", "still-full");

    let mut messages = Vec::new();
    while let Ok(message) = rx.try_recv() {
        messages.push(message);
    }
    let desync_count = messages
        .iter()
        .filter(|message| message.contains("\"desync\""))
        .count();
    assert_eq!(desync_count, 1);
    assert!(
        !messages
            .iter()
            .any(|message| message.contains("still-full")),
        "desync 标记之后没有排空前，输出必须整段跳过"
    );
}

/// exit 是终止性消息：镜像队列满时必须经 control 的 notifier 通道送达真实退出码。
#[test]
fn exit_falls_back_to_control_when_session_queue_is_full() {
    let emitter = WsEmitter::new();
    let mut control = emitter.subscribe_control();
    let _rx = emitter.subscribe("session-1");

    for index in 0..SESSION_CHANNEL_CAPACITY {
        emit_output(&emitter, "session-1", &format!("chunk-{index}"));
    }
    emitter
        .emit(
            EV::TERMINAL_EXIT,
            serde_json::json!({ "sessionId": "session-1", "exitCode": 5 }),
        )
        .expect("exit emit");

    let message = control.try_recv().expect("control fallback message");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message).expect("control json"),
        serde_json::json!({
            "type": "notifier",
            "event": "sessionExited",
            "sessionId": "session-1",
            "exitCode": 5,
        })
    );
}

/// 终止后订阅发送端必须被摘除：接收端排空积压后要看到通道关闭（而非永远悬挂），
/// WS 转发循环据此退出、桥的 close 兜底合成退出——exit 即使被满队列丢掉也不失联。
#[test]
fn exit_drops_session_subscribers_so_channel_closes_after_drain() {
    let emitter = WsEmitter::new();
    let mut rx = emitter.subscribe("session-1");

    for index in 0..SESSION_CHANNEL_CAPACITY {
        emit_output(&emitter, "session-1", &format!("chunk-{index}"));
    }
    emitter
        .emit(
            EV::TERMINAL_EXIT,
            serde_json::json!({ "sessionId": "session-1", "exitCode": 5 }),
        )
        .expect("exit emit");

    let mut drained = 0;
    while rx.try_recv().is_ok() {
        drained += 1;
    }
    assert_eq!(drained, SESSION_CHANNEL_CAPACITY, "积压必须先排空再关闭");
    assert!(
        matches!(rx.try_recv(), Err(mpsc::error::TryRecvError::Disconnected)),
        "排空后必须是 Disconnected 而非 Empty"
    );
    assert!(!emitter.has_active_subscriber("session-1"));
}

#[test]
fn session_subscriber_prevents_duplicate_control_killed() {
    let emitter = WsEmitter::new();
    let mut session_rx = emitter.subscribe("session-1");
    let mut control_rx = emitter.subscribe_control();

    emitter
        .emit(
            EV::SESSION_KILLED,
            serde_json::json!({
                "sessionId": "session-1",
                "reason": "mcp",
            }),
        )
        .expect("killed emit");

    assert!(session_rx.try_recv().is_ok());
    assert!(control_rx.try_recv().is_err());
}
