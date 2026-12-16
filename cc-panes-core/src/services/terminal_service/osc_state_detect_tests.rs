use super::*;
use std::time::Instant;

fn detector_for(cli_tool: &str) -> OscStateDetector {
    let registry = CliToolRegistry::with_builtin_adapters();
    OscStateDetector::new().with_osc7501_scope(Osc7501Scope::for_cli_tool(&registry, cli_tool))
}

/// shell 标签页
fn detector() -> OscStateDetector {
    detector_for("none")
}

/// Codex 0.177.4 实录序列：一轮完成、审批、按 Esc 打断。
#[test]
fn codex_terminal_state_maps_to_turn_events() {
    let mut d = detector_for("codex");
    let mut feed = |state: &str| run(&mut d, &osc(&format!("7501;state={state}")));
    assert!(feed("idle:app=codex").is_empty());
    assert_eq!(feed("working:app=codex"), vec![event("prompt-before")]);
    assert_eq!(
        feed("blocked:app=codex:kind=permission"),
        vec![event("waiting-input")]
    );
    assert_eq!(feed("working:app=codex"), vec![event("prompt-before")]);
    assert_eq!(feed("done:app=codex"), vec![event("turn-end")]);
    assert!(feed("idle:app=codex").is_empty());
    assert_eq!(feed("working:app=codex"), vec![event("prompt-before")]);
    assert_eq!(
        feed("idle:app=codex"),
        vec![OscSignal::AgyIdle { turn_ended: true }]
    );
    // 不带标签的、别家的都不收
    assert!(feed("working").is_empty());
    assert!(feed("working:app=antigravity").is_empty());
}

fn run(d: &mut OscStateDetector, input: &[u8]) -> Vec<OscSignal> {
    let mut out = Vec::new();
    d.process(input, |s| out.push(s));
    out
}

fn osc(body: &str) -> Vec<u8> {
    let mut v = vec![ESC, OSC_INTRO];
    v.extend_from_slice(body.as_bytes());
    v.extend_from_slice(&[ESC, ST_FINAL]);
    v
}

fn started(agent: &str) -> OscSignal {
    OscSignal::Started {
        agent: agent.into(),
    }
}

fn event(name: &str) -> OscSignal {
    OscSignal::Event { name: name.into() }
}

#[test]
fn arms_on_agent_command() {
    let mut d = detector();
    assert_eq!(
        run(&mut d, &osc("133;C;claude -p hello")),
        vec![started("claude")]
    );
}

#[test]
fn arms_on_pathed_wrapped_and_windows_commands() {
    let mut d = detector();
    assert_eq!(
        run(&mut d, &osc("133;C;/usr/local/bin/codex exec")),
        vec![started("codex")]
    );
    let mut d2 = detector();
    assert_eq!(
        run(&mut d2, &osc("133;C;npx claude")),
        vec![started("claude")]
    );
    let mut d3 = detector();
    assert_eq!(
        run(&mut d3, &osc(r"133;C;C:\Users\x\AppData\npm\claude.cmd")),
        vec![started("claude")]
    );
}

fn osc_bel(body: &str) -> Vec<u8> {
    let mut v = vec![ESC, OSC_INTRO];
    v.extend_from_slice(body.as_bytes());
    v.push(BEL);
    v
}

/// agy 1.5.22 交互会话实录的 OSC 7501 序列（BEL 结尾），按原始顺序：
/// 启动 auth 闪烁 → 信任目录确认 → working → 工具审批 → working → done → idle → 退出时 idle。
/// msg 的 base64 原文保留（"Sign in required" / "Trust this folder?" /
/// "Run Curl Shell Command" / "Approve Bash: rm -f /tmp/agy-probe-nonexistent-xyz" / "DONE"）。
const AGY_RECORDED: &[&str] = &[
    "7501;state=blocked:kind=auth:app=antigravity:msg=U2lnbiBpbiByZXF1aXJlZA==",
    "7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/",
    "7501;state=working:app=antigravity:msg=UnVuIEN1cmwgU2hlbGwgQ29tbWFuZA==",
    "7501;state=blocked:kind=permission:app=antigravity:msg=QXBwcm92ZSBCYXNoOiBybSAtZiAvdG1wL2FneS1wcm9iZS1ub25leGlzdGVudC14eXo=",
    "7501;state=working:app=antigravity:msg=UnVuIEN1cmwgU2hlbGwgQ29tbWFuZA==",
    "7501;state=done:app=antigravity:msg=RE9ORQ==",
    "7501;state=idle:app=antigravity",
    "7501;state=idle:app=antigravity",
];

#[test]
fn agy_osc7501_recorded_session_maps_to_cc_pane_events() {
    let mut d = detector();
    let mut bytes = Vec::new();
    for (i, body) in AGY_RECORDED.iter().enumerate() {
        // 夹上 TUI 重绘噪声（CSI / SGR / 光标）与普通文本
        bytes.extend_from_slice(
            format!("\x1b[{}A\x1b[2K\x1b[38;5;245mline {i}\x1b[0m", i + 1).as_bytes(),
        );
        bytes.extend_from_slice(&osc_bel(body));
    }
    bytes.extend_from_slice(b"\x1b[0 q");

    assert_eq!(
        run(&mut d, &bytes),
        vec![
            event("waiting-input"),
            event("prompt-before"),
            event("waiting-input"),
            event("prompt-before"),
            event("turn-end"),
        ]
    );
    assert!(d.armed, "agy status reports arm the detector");
}

#[test]
fn agy_osc7501_startup_auth_flash_then_idle_is_silent() {
    let mut d = detector();
    let input = [
        osc_bel("7501;state=blocked:kind=auth:app=antigravity:msg=U2lnbiBpbiByZXF1aXJlZA=="),
        osc_bel("7501;state=idle:app=antigravity"),
    ]
    .concat();
    assert!(run(&mut d, &input).is_empty());
}

#[test]
fn agy_osc7501_cancel_idle_ends_turn_and_failed_reports_error() {
    let mut d = detector();
    let input = [
        osc_bel("7501;state=working:app=antigravity"),
        osc_bel("7501;state=working:app=antigravity:msg=eA=="),
        osc_bel("7501;state=idle:app=antigravity"),
        osc_bel("7501;state=working:app=antigravity"),
        osc("7501;state=failed:app=antigravity"),
    ]
    .concat();
    assert_eq!(
        run(&mut d, &input),
        vec![
            event("prompt-before"),
            OscSignal::AgyIdle { turn_ended: true },
            event("prompt-before"),
            event("error"),
        ]
    );
}

/// done 的 msg 是 base64 的最终回复，长回复会超过 OSC_MAX：状态仍要报出来。
#[test]
fn agy_osc7501_long_done_message_still_ends_the_turn() {
    let mut d = detector();
    run(&mut d, &osc_bel("7501;state=working:app=antigravity"));
    let long_msg = "QUJD".repeat(OSC_MAX);
    let done = osc_bel(&format!("7501;state=done:app=antigravity:msg={long_msg}"));
    assert_eq!(run(&mut d, &done), vec![event("turn-end")]);
    // 后续序列不受影响
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
        vec![event("prompt-before")]
    );
}

#[test]
fn agy_osc7501_query_split_chunks_and_unknown_states() {
    let mut d = detector();
    // 能力查询与未知状态
    assert!(run(&mut d, &osc_bel("7501;?")).is_empty());
    assert!(run(&mut d, &osc_bel("7501;state=sleeping:app=antigravity")).is_empty());
    assert!(run(&mut d, &osc_bel("7501;kind=permission")).is_empty());
    // 跨 chunk 分片
    let seq = osc_bel("7501;state=blocked:kind=permission:app=antigravity");
    let (a, b) = seq.split_at(9);
    assert!(run(&mut d, a).is_empty());
    assert_eq!(run(&mut d, b), vec![event("waiting-input")]);
}

/// 审阅 #2：别的 CLI 的 PTY 上，7501（带不带 app 标签）一概不进状态机，也不武装。
#[test]
fn agy_osc7501_is_ignored_on_other_cli_ptys() {
    let mut d = detector_for("claude");
    let input = [
        osc_bel("7501;state=working:app=antigravity"),
        osc_bel("7501;state=blocked:kind=permission"),
        osc_bel("7501;state=done:app=antigravity"),
    ]
    .concat();
    assert!(run(&mut d, &input).is_empty());
    assert!(!d.armed, "foreign 7501 must not arm the detector");
    // 没武装：之后的 133;D 不会被当成 agent 退出
    assert!(run(&mut d, &osc("133;D;0")).is_empty());
}

/// 普通 shell 标签页：只认带 `app=antigravity` 的；不带标签或别的 app 一概忽略。
#[test]
fn agy_osc7501_shell_pty_requires_the_app_tag() {
    let mut d = detector();
    let untagged = [
        osc_bel("7501;state=working"),
        osc_bel("7501;state=blocked:kind=permission:app=other"),
        osc_bel("7501;state=idle"),
    ]
    .concat();
    assert!(run(&mut d, &untagged).is_empty());
    assert!(!d.armed);
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
        vec![event("prompt-before")]
    );
}

/// 不带 app 的变体只在 agy 自己的 PTY 上接受。
#[test]
fn agy_osc7501_app_less_variant_only_on_the_agy_pty() {
    let mut d = detector_for("antigravity");
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=working")),
        vec![event("prompt-before")]
    );
    // 明确是别的 app：即使在 agy PTY 上也不认
    assert!(run(&mut d, &osc_bel("7501;state=done:app=other")).is_empty());
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=done")),
        vec![event("turn-end")]
    );
}

/// 同一个 shell 里第二次跑 agy：命令结束（133;D）要清掉上一次的去重状态。
#[test]
fn agy_osc7501_state_resets_between_runs() {
    let mut d = detector();
    // 第一次：working 后被 Ctrl-C 打断，没有 done / idle
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
        vec![event("prompt-before")]
    );
    assert_eq!(
        run(&mut d, &osc("133;D;130")),
        vec![OscSignal::CommandExited {
            exit_code: Some(130)
        }]
    );
    // 第二次：首个 working 不能被当成「同一状态连发」吞掉
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
        vec![event("prompt-before")]
    );
}

fn run_at(d: &mut OscStateDetector, input: &[u8], now: Instant) -> Vec<OscSignal> {
    let mut out = Vec::new();
    d.process_at(input, now, |s| out.push(s));
    out
}

/// 审阅 #5：启动时的信任目录确认 → idle 没进过 working，不算一轮结束（不加 turn、不发
/// 「完成」）；回到「启动中」。
#[test]
fn agy_osc7501_trust_prompt_then_idle_is_not_a_turn_end() {
    let mut d = detector();
    let input = [
        osc_bel("7501;state=blocked:kind=auth:app=antigravity"),
        osc_bel("7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/"),
        osc_bel("7501;state=idle:app=antigravity"),
    ]
    .concat();
    assert_eq!(
        run(&mut d, &input),
        vec![
            event("waiting-input"),
            OscSignal::AgyIdle { turn_ended: false }
        ]
    );
    // 真正的一轮：working → 审批 → idle（中途取消）才算结束
    let turn = [
        osc_bel("7501;state=working:app=antigravity"),
        osc_bel("7501;state=blocked:kind=permission:app=antigravity"),
        osc_bel("7501;state=idle:app=antigravity"),
    ]
    .concat();
    assert_eq!(
        run(&mut d, &turn),
        vec![
            event("prompt-before"),
            event("waiting-input"),
            OscSignal::AgyIdle { turn_ended: true }
        ]
    );
}

/// auth 只在启动瞬间一闪时忽略：持续超过阈值、或已经工作过之后再出现，就是真的在等登录。
#[test]
fn agy_osc7501_persistent_auth_becomes_waiting_input() {
    let t0 = Instant::now();
    let mut d = detector();
    let auth = osc_bel("7501;state=blocked:kind=auth:app=antigravity");
    assert!(run_at(&mut d, &auth, t0).is_empty());
    // 阈值内的后续输出：仍按启动闪烁处理
    assert!(run_at(&mut d, b"redraw", t0 + AGY_AUTH_PERSIST / 2).is_empty());
    // 超过阈值的下一段输出：报等待输入（只报一次）
    assert_eq!(
        run_at(&mut d, b"login url", t0 + AGY_AUTH_PERSIST),
        vec![event("waiting-input")]
    );
    assert!(run_at(&mut d, &auth, t0 + AGY_AUTH_PERSIST * 2).is_empty());

    // 工作过之后的 auth（登录过期）立即算等待输入
    let mut d = detector();
    run_at(&mut d, &osc_bel("7501;state=working:app=antigravity"), t0);
    run_at(&mut d, &osc_bel("7501;state=done:app=antigravity"), t0);
    assert_eq!(run_at(&mut d, &auth, t0), vec![event("waiting-input")]);
}

/// 启动闪烁后很快 idle：不报任何东西，挂起的 auth 也清掉（之后不会迟到地报等待输入）。
#[test]
fn agy_osc7501_auth_flash_cleared_by_idle_never_reports_late() {
    let t0 = Instant::now();
    let mut d = detector();
    let input = [
        osc_bel("7501;state=blocked:kind=auth:app=antigravity"),
        osc_bel("7501;state=idle:app=antigravity"),
    ]
    .concat();
    assert!(run_at(&mut d, &input, t0).is_empty());
    assert!(run_at(&mut d, b"later output", t0 + AGY_AUTH_PERSIST * 3).is_empty());
}

/// 审阅 #6：done 的 msg 跨过 2 KiB 缓冲上限时，BEL / ST 两种结束符、分多个 chunk 到达都要报。
#[test]
fn agy_osc7501_long_done_across_the_cap_with_bel_and_st() {
    let header = "7501;state=done:app=antigravity:msg=";
    for body_len in [OSC_MAX - 1, OSC_MAX, OSC_MAX + 1, OSC_MAX * 40] {
        let msg = "A".repeat(body_len.saturating_sub(header.len()));
        let body = format!("{header}{msg}");
        for seq in [osc_bel(&body), osc(&body)] {
            let mut d = detector();
            run(&mut d, &osc_bel("7501;state=working:app=antigravity"));
            // 拆成 4 KiB 的 chunk 喂（PTY 读线程的 buf 大小）
            let mut got = Vec::new();
            for chunk in seq.chunks(4096) {
                got.extend(run(&mut d, chunk));
            }
            assert_eq!(got, vec![event("turn-end")], "len {body_len}");
            assert_eq!(d.state, State::Ground);
            assert!(d.osc.is_empty() && d.osc_truncated == 0);
        }
    }
}

/// 超过 2 KiB + 256 KiB 的 7501 整条丢弃，之后的序列照常解析（不会吞掉后续输出）。
#[test]
fn agy_osc7501_overflow_beyond_skip_limit_recovers() {
    let mut d = detector();
    run(&mut d, &osc_bel("7501;state=working:app=antigravity"));
    let msg = "B".repeat(OSC_MAX + OSC7501_SKIP_MAX + 16);
    let runaway = osc_bel(&format!("7501;state=done:app=antigravity:msg={msg}"));
    let mut got = Vec::new();
    for chunk in runaway.chunks(4096) {
        got.extend(run(&mut d, chunk));
    }
    assert!(got.is_empty(), "runaway sequence is dropped: {got:?}");
    assert_eq!(
        run(
            &mut d,
            &osc_bel("7501;state=done:app=antigravity:msg=RE9ORQ==")
        ),
        vec![event("turn-end")]
    );
    // 非 7501 的超长 OSC 不会把截断标记带进下一条
    let long_title = osc(&format!("0;{}", "t".repeat(OSC_MAX * 2)));
    assert!(run(&mut d, &long_title).is_empty());
    assert_eq!(
        run(&mut d, &osc_bel("7501;state=working:app=antigravity")),
        vec![event("prompt-before")]
    );
}

#[test]
fn does_not_arm_on_other_commands() {
    let mut d = detector();
    assert!(run(&mut d, &osc("133;C;vim src/main.rs")).is_empty());
    assert!(run(&mut d, &osc("133;C;cat claude.txt")).is_empty());
    assert!(run(&mut d, &osc("133;C;claudexyz")).is_empty());
}

#[test]
fn ccpanes_marker_silently_arms_and_carries_event() {
    let mut d = detector();
    // 自武装不发 Started（避免 SessionInit 闪烁），只发事件本身
    assert_eq!(
        run(&mut d, &osc("777;notify;CCPanes;claude;prompt-before")),
        vec![event("prompt-before")]
    );
    assert!(d.armed);
    assert_eq!(
        run(&mut d, &osc("777;notify;CCPanes;claude;turn-end")),
        vec![event("turn-end")]
    );
    // 武装后 133;D 能上报退出
    assert_eq!(
        run(&mut d, &osc("133;D;0")),
        vec![OscSignal::CommandExited { exit_code: Some(0) }]
    );
}

#[test]
fn ccpanes_marker_rejects_unknown_agent() {
    let mut d = detector();
    assert!(run(&mut d, &osc("777;notify;CCPanes;evil;turn-end")).is_empty());
    // 同一 chunk 里合法 agent 仍生效
    assert_eq!(
        run(&mut d, &osc("777;notify;CCPanes;codex;waiting-input")),
        vec![event("waiting-input")]
    );
}

#[test]
fn foreign_osc777_and_osc9_are_ignored() {
    // 第三方通知不映射状态：armed 与否都不产生信号（防误报 WaitingInput）
    let mut d = detector();
    assert!(run(&mut d, &osc("777;notify;Other;ready")).is_empty());
    assert!(run(&mut d, &osc("9;needs you")).is_empty());
    run(&mut d, &osc("133;C;codex"));
    assert!(run(&mut d, &osc("777;notify;Other;ready")).is_empty());
    assert!(run(&mut d, &osc("9;needs you")).is_empty());
}

fn progress(state: ProgressState, p: u8) -> OscSignal {
    OscSignal::Progress { state, progress: p }
}

#[test]
fn osc94_maps_progress_states() {
    // F5 徽章兜底通道：running/paused/error/indeterminate/none 各子状态
    let mut d = detector();
    assert_eq!(
        run(&mut d, &osc("9;4;1;50")),
        vec![progress(ProgressState::Running, 50)]
    );
    assert_eq!(
        run(&mut d, &osc("9;4;2;0")),
        vec![progress(ProgressState::Paused, 0)]
    );
    assert_eq!(
        run(&mut d, &osc("9;4;3")),
        vec![progress(ProgressState::Error, 0)]
    );
    assert_eq!(
        run(&mut d, &osc("9;4;4;100")),
        vec![progress(ProgressState::Indeterminate, 100)]
    );
    assert_eq!(
        run(&mut d, &osc("9;4;0")),
        vec![progress(ProgressState::None, 0)]
    );
}

#[test]
fn osc94_does_not_arm_or_touch_state_machine() {
    // Progress 是独立通道：不武装（后续 133;D 仍无信号），不发 Started/Event
    let mut d = detector();
    assert_eq!(
        run(&mut d, &osc("9;4;1;50")),
        vec![progress(ProgressState::Running, 50)]
    );
    assert!(!d.armed);
    // 未武装：133;D 不产生 CommandExited（证明没进状态机通道）
    assert!(run(&mut d, &osc("133;D;0")).is_empty());
}

#[test]
fn osc94_clamps_and_rejects_bad_values() {
    let mut d = detector();
    // progress > 100 钳制到 100
    assert_eq!(
        run(&mut d, &osc("9;4;1;255")),
        vec![progress(ProgressState::Running, 100)]
    );
    // 非法 state（>4）忽略
    assert!(run(&mut d, &osc("9;4;5;10")).is_empty());
    // 非进度格式的 OSC 9（纯通知文本）仍忽略——保持防误报约束
    assert!(run(&mut d, &osc("9;some notification text")).is_empty());
    // 非数字 state 忽略
    assert!(run(&mut d, &osc("9;4;abc;10")).is_empty());
}

#[test]
fn osc94_bel_terminated_and_split_chunks() {
    // BEL 终止符同样解析
    let mut d = detector();
    let mut seq = vec![ESC, OSC_INTRO];
    seq.extend_from_slice(b"9;4;1;75");
    seq.push(BEL);
    assert_eq!(
        run(&mut d, &seq),
        vec![progress(ProgressState::Running, 75)]
    );
    // 跨 chunk 分片
    let mut d2 = detector();
    assert!(run(&mut d2, &[ESC, OSC_INTRO]).is_empty());
    assert!(run(&mut d2, b"9;4;2").is_empty());
    let mut out = run(&mut d2, b";30");
    out.extend(run(&mut d2, &[ESC, ST_FINAL]));
    assert_eq!(out, vec![progress(ProgressState::Paused, 30)]);
}

#[test]
fn command_exit_carries_exit_code_and_disarms() {
    let mut d = detector();
    run(&mut d, &osc("133;C;claude"));
    assert_eq!(
        run(&mut d, &osc("133;D;0")),
        vec![OscSignal::CommandExited { exit_code: Some(0) }]
    );
    // 已解除武装：重复 D 无信号
    assert!(run(&mut d, &osc("133;D;0")).is_empty());
    // 未武装时 D 无信号（普通 shell 命令结束）
    let mut d2 = detector();
    assert!(run(&mut d2, &osc("133;D;1")).is_empty());
}

#[test]
fn exit_code_absent_is_none() {
    let mut d = detector();
    run(&mut d, &osc("133;C;claude"));
    assert_eq!(
        run(&mut d, &osc("133;D")),
        vec![OscSignal::CommandExited { exit_code: None }]
    );
}

#[test]
fn ignores_bell_and_plain_output() {
    let mut d = detector();
    run(&mut d, &osc("133;C;claude"));
    assert!(run(&mut d, &[BEL]).is_empty());
    assert!(run(&mut d, b"thinking...\x07more").is_empty());
}

#[test]
fn bel_terminated_osc_title_is_ignored() {
    let mut d = detector();
    run(&mut d, &osc("133;C;claude"));
    let mut seq = vec![ESC, OSC_INTRO];
    seq.extend_from_slice(b"0;set title");
    seq.push(BEL);
    assert!(run(&mut d, &seq).is_empty());
}

#[test]
fn bel_terminates_ccpanes_marker() {
    // BEL 与 ESC\ 一样是合法 OSC 终止符
    let mut d = detector();
    let mut seq = vec![ESC, OSC_INTRO];
    seq.extend_from_slice(b"777;notify;CCPanes;claude;turn-end");
    seq.push(BEL);
    assert_eq!(run(&mut d, &seq), vec![event("turn-end")]);
}

#[test]
fn sequence_split_across_chunks() {
    let mut d = detector();
    assert!(run(&mut d, &[ESC, OSC_INTRO]).is_empty());
    assert!(run(&mut d, b"133;C;cla").is_empty());
    let mut out = run(&mut d, b"ude");
    out.extend(run(&mut d, &[ESC, ST_FINAL]));
    assert_eq!(out, vec![started("claude")]);
}

#[test]
fn oversized_osc_is_dropped_without_panic() {
    let mut d = detector();
    run(&mut d, &osc("133;C;claude"));
    let mut seq = vec![ESC, OSC_INTRO];
    seq.extend(std::iter::repeat_n(b'x', OSC_MAX + 100));
    seq.extend_from_slice(&[ESC, ST_FINAL]);
    assert!(run(&mut d, &seq).is_empty());
    // 后续序列不受影响
    assert_eq!(
        run(&mut d, &osc("777;notify;CCPanes;claude;turn-end")),
        vec![event("turn-end")]
    );
}

#[test]
fn ground_skip_scan_handles_csi_flood() {
    // TUI 典型输出：大量 CSI/SGR 序列夹杂正文，其间的 OSC 标记仍被解析
    let mut d = detector();
    let mut stream = Vec::new();
    for _ in 0..50 {
        stream.extend_from_slice(b"\x1b[2K\x1b[38;5;208mspinner frame\x1b[0m\r");
    }
    stream.extend_from_slice(&osc("777;notify;CCPanes;claude;waiting-input"));
    stream.extend_from_slice(b"\x1b[1mmore output\x1b[0m");
    assert_eq!(run(&mut d, &stream), vec![event("waiting-input")]);
}

#[test]
fn overlong_event_name_is_rejected() {
    let mut d = detector();
    let long = "x".repeat(65);
    assert!(run(&mut d, &osc(&format!("777;notify;CCPanes;claude;{long}"))).is_empty());
}
