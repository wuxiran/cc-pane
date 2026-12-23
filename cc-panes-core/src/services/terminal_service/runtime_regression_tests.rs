use super::tests::{install_recording_session, terminal_service_for_test};
use super::*;

#[test]
fn issue64_output_proof_requires_wait_and_readable_final_archive() {
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "proof", Arc::new(Mutex::new(Vec::new())));
    service.apply_hook_status("proof", SessionStatus::Exited);
    let output = service.get_session_output("proof", 0).unwrap();
    assert_eq!(output.exited, Some(false));
    assert_eq!(output.retained, Some(false));
    let buffer = {
        let sessions = service.host.lock_sessions().unwrap();
        let session = sessions.get("proof").unwrap();
        *session.exit_code.lock().unwrap() = Some(7); // the real waiter's result slot
        session.output_buffer.clone()
    };
    buffer.lock().unwrap().push("kept in memory");
    let output = service.get_session_output("proof", 0).unwrap();
    assert_eq!(output.exited, Some(true));
    assert_eq!(output.retained, Some(false));
    output_archive::persist(&service.app_paths, "proof", &["final".into()], Some(7)).unwrap();
    let output = service.get_session_output("proof", 0).unwrap();
    assert_eq!((output.exited, output.retained), (Some(true), Some(true)));
    test_session_tests::remove_session(&service, "proof");
    let output = service.get_session_output("proof", 1).unwrap();
    assert_eq!(output.lines, ["final"]);
    assert_eq!((output.exited, output.retained), (Some(true), Some(true)));
    // A late kill snapshot cannot overwrite the final waiter snapshot.
    output_archive::persist(&service.app_paths, "proof", &["older".into()], None).unwrap();
    assert_eq!(
        service.get_session_output("proof", 1).unwrap().lines,
        ["final"]
    );
}

#[test]
fn issue64_unreadable_archive_does_not_hide_memory_output() {
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "broken", Arc::new(Mutex::new(Vec::new())));
    service
        .host
        .lock_sessions()
        .unwrap()
        .get("broken")
        .unwrap()
        .output_buffer
        .lock()
        .unwrap()
        .push("memory tail");
    let archive = service.app_paths.data_dir().join("terminal-output");
    std::fs::create_dir_all(&archive).unwrap();
    std::fs::write(archive.join("broken.output"), b"invalid json").unwrap();
    let output = service.get_session_output("broken", 1).unwrap();
    assert_eq!(output.lines, ["memory tail"]);
    assert_eq!(output.retained, Some(false));
    test_session_tests::remove_session(&service, "broken");
    assert!(service.get_session_output("broken", 1).is_err());
}

#[test]
fn issue64_legacy_output_and_old_daemon_never_imply_exit() {
    let old: SessionOutput =
        serde_json::from_str(r#"{"sessionId":"old","lines":["tail"]}"#).unwrap();
    assert_eq!((old.exited, old.retained), (None, None));
    let (service, _dir) = terminal_service_for_test();
    crate::services::write_session_output(&service.app_paths, "old", &["tail".into()]).unwrap();
    let output = service.get_session_output("old", 0).unwrap();
    assert_eq!((output.exited, output.retained), (None, Some(true)));
}

#[test]
fn issue64_daemon_osc_permission_survives_redraw_until_input_or_hook() {
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "osc", Arc::new(Mutex::new(Vec::new())));
    let (status, hook) = {
        let session_meta = service.session_meta.lock().unwrap();
        let session = session_meta.get("osc").unwrap();
        (session.status.clone(), session.hook_updated_at.clone())
    };
    let machine = osc_fallback_state_machine(
        status.clone(),
        hook.clone(),
        Arc::new(crate::events::NoopNotifier),
        false,
    );
    let mut detector = osc_state_detect::OscStateDetector::new();
    for fragment in ["\x1b]777;notify;CCPanes;codex;waiting-", "input\x07"] {
        detector.process(fragment.as_bytes(), |signal| {
            apply_osc_signal(&machine, "osc", signal)
        });
    }
    assert_eq!(*status.lock().unwrap(), SessionStatus::WaitingInput);
    *hook.lock().unwrap() = Some(Instant::now() - Duration::from_secs(5100));
    assert_eq!(
        update_pty_status(&status, &hook, false, SessionStatus::Active, Instant::now()).0,
        SessionStatus::WaitingInput
    );
    // Focus reports and terminal replies are not permission answers.
    service.note_user_input("osc", "\x1b[I");
    assert_eq!(*status.lock().unwrap(), SessionStatus::WaitingInput);
    service.write("osc", "\r").unwrap();
    assert_eq!(*status.lock().unwrap(), SessionStatus::Active);
    service.apply_hook_status("osc", SessionStatus::WaitingInput);
    service.apply_hook_status("osc", SessionStatus::ToolRunning);
    assert_eq!(*status.lock().unwrap(), SessionStatus::ToolRunning);
}

#[test]
fn issue64_slash_detection_rejects_multiline_paths_and_control_sequences() {
    for text in [
        "/clear",
        "/compact keep API details",
        "/model opus",
        "/project:review",
    ] {
        assert!(is_native_slash_command(text));
    }
    for text in [
        "/",
        "/tmp/repo",
        "/compact\nmore",
        "/clear\r",
        "/clear\x1b[A",
        " /clear",
    ] {
        assert!(!is_native_slash_command(text));
    }
}

#[test]
fn issue64_pi_cwd_override_does_not_rewrite_workspace_identity() {
    let (service, dir) = super::tests::pi_rpc_test_service();
    let project = dir.path().join("project");
    let workspace = dir.path().join("workspace");
    let override_dir = dir.path().join("override");
    for path in [&project, &workspace, &override_dir] {
        std::fs::create_dir(path).unwrap();
    }
    let mut request = super::tests::pi_rpc_request(&project);
    request.workspace_path = Some(workspace.to_string_lossy().into_owned());
    assert_eq!(
        service.build_pi_rpc_launch_spec(&request).unwrap().cwd,
        workspace.to_string_lossy()
    );
    request.launch_cwd = Some(override_dir.to_string_lossy().into_owned());
    assert_eq!(
        service.build_pi_rpc_launch_spec(&request).unwrap().cwd,
        override_dir.to_string_lossy()
    );
    assert_eq!(request.project_path, project.to_string_lossy());
    assert_eq!(request.workspace_path.as_deref(), workspace.to_str());
    request.launch_cwd = Some(dir.path().join("missing").to_string_lossy().into_owned());
    assert!(service.build_pi_rpc_launch_spec(&request).is_err());
}

/// 聚焦空闲 Claude 面板时 TUI 重绘的一帧：最后一行是输入框下边框，推断为 Active。
const IDLE_INPUT_BOX_REDRAW: &str =
    "\x1b[?25l\x1b[2K\x1b[1A\x1b[2K╭────────────────────╮\r\n│ >                  │\r\n╰────────────────────╯";

fn session_status_handles(
    service: &TerminalService,
    id: &str,
) -> (Arc<Mutex<SessionStatus>>, Arc<Mutex<Option<Instant>>>) {
    let session_meta = service.session_meta.lock().unwrap();
    let session = session_meta.get(id).unwrap();
    (session.status.clone(), session.hook_updated_at.clone())
}

#[test]
fn hook_idle_survives_focus_redraw_after_authority_window() {
    assert_eq!(infer_status(IDLE_INPUT_BOX_REDRAW), SessionStatus::Active);
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "idle", Arc::new(Mutex::new(Vec::new())));
    let (status, hook) = session_status_handles(&service, "idle");
    // HTTP 通道：TurnEnd → Idle。
    service.apply_hook_status("idle", SessionStatus::Idle);
    let received_at = hook.lock().unwrap().unwrap();
    let inferred = infer_status(IDLE_INPUT_BOX_REDRAW);
    assert_eq!(
        update_pty_status(
            &status,
            &hook,
            false,
            inferred,
            received_at + Duration::from_secs(31 * 60)
        ),
        (SessionStatus::Idle, true),
    );
    // 强等待推断同样不得把 hook Idle 改成 WaitingInput。
    assert_eq!(
        update_pty_status(
            &status,
            &hook,
            false,
            SessionStatus::WaitingInput,
            received_at + Duration::from_secs(31 * 60)
        )
        .0,
        SessionStatus::Idle,
    );
    // 焦点上报不是提交，不释放保护。
    service.write("idle", "\x1b[I").unwrap();
    service.write("idle", "abc").unwrap();
    assert_eq!(
        update_pty_status(&status, &hook, false, inferred, Instant::now()).0,
        SessionStatus::Idle
    );
}

#[test]
fn osc_hook_idle_survives_redraw_and_prompt_before_enters_thinking() {
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "osc-idle", Arc::new(Mutex::new(Vec::new())));
    let (status, hook) = session_status_handles(&service, "osc-idle");
    let machine = osc_fallback_state_machine(
        status.clone(),
        hook.clone(),
        Arc::new(crate::events::NoopNotifier),
        false,
    );
    let mut detector = osc_state_detect::OscStateDetector::new();
    let mut feed = |marker: &str| {
        detector.process(marker.as_bytes(), |signal| {
            apply_osc_signal(&machine, "osc-idle", signal)
        });
    };
    feed("\x1b]777;notify;CCPanes;claude;turn-end\x07");
    assert_eq!(*status.lock().unwrap(), SessionStatus::Idle);
    *hook.lock().unwrap() = Some(Instant::now() - Duration::from_secs(120));
    let inferred = infer_status(IDLE_INPUT_BOX_REDRAW);
    assert_eq!(
        update_pty_status(&status, &hook, false, inferred, Instant::now()),
        (SessionStatus::Idle, true),
    );
    // 离开 Idle 靠下一个 hook：PromptBefore → Thinking，随后重绘仍受 30s 窗口保护。
    feed("\x1b]777;notify;CCPanes;claude;prompt-before\x07");
    assert_eq!(*status.lock().unwrap(), SessionStatus::Thinking);
    assert_eq!(
        update_pty_status(&status, &hook, false, inferred, Instant::now()).0,
        SessionStatus::Thinking
    );
}

#[test]
fn pty_only_session_still_follows_inference_from_idle() {
    // 没有 hook 的 CLI：hook_updated_at 恒为 None，推断照常生效。
    let status = Mutex::new(SessionStatus::Idle);
    let hook = Mutex::new(None);
    assert_eq!(
        update_pty_status(
            &status,
            &hook,
            false,
            infer_status(IDLE_INPUT_BOX_REDRAW),
            Instant::now()
        ),
        (SessionStatus::Active, false),
    );
}

#[test]
fn submitted_input_releases_hook_idle_guard() {
    // shell 标签里 agent 退出（OSC 133;D → Idle）后用户跑别的命令：没有 hook 再来，
    // 提交输入后必须恢复 PTY 推断，否则永远卡在 Idle。
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "shell", Arc::new(Mutex::new(Vec::new())));
    let (status, hook) = session_status_handles(&service, "shell");
    service.apply_hook_status("shell", SessionStatus::Idle);
    *hook.lock().unwrap() = Some(Instant::now() - Duration::from_secs(120));
    service.write("shell", "cargo build\r").unwrap();
    assert_eq!(*status.lock().unwrap(), SessionStatus::Idle);
    assert_eq!(
        update_pty_status(&status, &hook, false, SessionStatus::Active, Instant::now()),
        (SessionStatus::Active, false),
    );
}

#[test]
fn enter_coalesced_with_focus_report_releases_hook_idle_guard() {
    // 前端 terminalInputQueue 会把回车与紧随的焦点上报拼成一次写入。
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "coalesced", Arc::new(Mutex::new(Vec::new())));
    let (status, hook) = session_status_handles(&service, "coalesced");
    service.apply_hook_status("coalesced", SessionStatus::Idle);
    *hook.lock().unwrap() = Some(Instant::now() - Duration::from_secs(120));
    service.write("coalesced", "x\r\x1b[O").unwrap();
    assert!(hook.lock().unwrap().is_none());
    assert_eq!(
        update_pty_status(&status, &hook, false, SessionStatus::Active, Instant::now()),
        (SessionStatus::Active, false),
    );
}

#[test]
fn submit_text_releases_hook_idle_guard() {
    let (service, _dir) = terminal_service_for_test();
    install_recording_session(&service, "submit", Arc::new(Mutex::new(Vec::new())));
    let (status, hook) = session_status_handles(&service, "submit");
    service.apply_hook_status("submit", SessionStatus::Idle);
    *hook.lock().unwrap() = Some(Instant::now() - Duration::from_secs(120));
    service.submit_text_to_session("submit", "hello").unwrap();
    assert!(hook.lock().unwrap().is_none());
    assert_eq!(*status.lock().unwrap(), SessionStatus::Idle);
    assert_eq!(
        update_pty_status(&status, &hook, false, SessionStatus::Active, Instant::now()),
        (SessionStatus::Active, false),
    );
}

#[test]
fn single_redraw_burst_does_not_release_hook_idle_guard() {
    let status = Mutex::new(SessionStatus::Idle);
    let hook = Mutex::new(Some(Instant::now()));
    let mut streak = IdleOutputStreak::default();
    let start = Instant::now();
    // 聚焦重绘：几十毫秒内的几个 chunk，然后安静。
    for ms in [0u64, 20, 40, 80, 150] {
        assert!(!release_hook_idle_on_sustained_output(
            &status,
            &hook,
            &mut streak,
            start + Duration::from_millis(ms),
        ));
    }
    // 间隔超过 1 秒后的又一次突发重新计时，不与上一段累加。
    for ms in [3_000u64, 3_050, 3_200, 5_000, 5_100] {
        assert!(!release_hook_idle_on_sustained_output(
            &status,
            &hook,
            &mut streak,
            start + Duration::from_millis(ms),
        ));
    }
    assert!(hook.lock().unwrap().is_some());
    assert_eq!(
        update_pty_status(&status, &hook, false, SessionStatus::Active, start).0,
        SessionStatus::Idle
    );
}

#[test]
fn sustained_output_releases_hook_idle_guard() {
    let status = Mutex::new(SessionStatus::Idle);
    let hook = Mutex::new(Some(Instant::now()));
    let mut streak = IdleOutputStreak::default();
    let start = Instant::now();
    let mut released_at = None;
    // 每 500ms 一个 chunk，持续 5 秒（例如 shell 里跑 build）。
    for step in 0..=10u64 {
        let now = start + Duration::from_millis(step * 500);
        if release_hook_idle_on_sustained_output(&status, &hook, &mut streak, now) {
            released_at = Some(step * 500);
            break;
        }
    }
    assert_eq!(released_at, Some(4_000));
    assert!(hook.lock().unwrap().is_none());
    let later = start + Duration::from_secs(5) + Duration::from_secs(60);
    assert_eq!(
        update_pty_status(&status, &hook, false, SessionStatus::Active, later),
        (SessionStatus::Active, false),
    );
}

#[test]
fn sustained_output_streak_ignores_non_idle_status() {
    // 非 Idle（例如 hook Thinking）期间的输出不计入，也不碰 hook 时间戳。
    let status = Mutex::new(SessionStatus::Thinking);
    let hook = Mutex::new(Some(Instant::now()));
    let mut streak = IdleOutputStreak::default();
    let start = Instant::now();
    for step in 0..=20u64 {
        assert!(!release_hook_idle_on_sustained_output(
            &status,
            &hook,
            &mut streak,
            start + Duration::from_millis(step * 500),
        ));
    }
    assert!(hook.lock().unwrap().is_some());
}

/// agy OSC 7501 端到端（检测器 → apply_osc_signal → 状态机）：启动信任框 → idle 回到「启动中」
/// 而不是「完成」；一轮里 HTTP 报了 error 之后的 idle 不洗掉 Error；别的 CLI 的 PTY 不受影响。
#[test]
fn agy_osc7501_idle_paths_reach_the_state_machine_correctly() {
    let machine = crate::services::SessionStateMachine::new();
    let machine = Arc::new(machine);
    let mut detector = osc_state_detect::OscStateDetector::new().with_osc7501_scope(
        osc_state_detect::Osc7501Scope::for_cli_tool(
            &cc_cli_adapters::CliToolRegistry::with_builtin_adapters(),
            "antigravity",
        ),
    );
    let mut feed = |body: &str| {
        let seq = format!("\x1b]7501;{body}\x07");
        detector.process(seq.as_bytes(), |signal| {
            apply_osc_signal(&machine, "agy", signal)
        });
    };
    feed("state=blocked:kind=permission:app=antigravity");
    assert_eq!(
        machine.snapshot("agy").unwrap().status,
        SessionStatus::WaitingInput
    );
    feed("state=idle:app=antigravity");
    let snap = machine.snapshot("agy").unwrap();
    assert_eq!(snap.status, SessionStatus::Initializing);
    assert_eq!(snap.turn_seq, 0, "trust prompt is not a turn");

    feed("state=working");
    machine.on_event(
        "agy",
        &cc_cli_adapters::CcPaneEvent::Error,
        None,
        &serde_json::json!({"terminationReason": "ERROR"}),
    );
    feed("state=idle");
    assert_eq!(
        machine.snapshot("agy").unwrap().status,
        SessionStatus::Error
    );

    let mut other = osc_state_detect::OscStateDetector::new().with_osc7501_scope(
        osc_state_detect::Osc7501Scope::for_cli_tool(
            &cc_cli_adapters::CliToolRegistry::with_builtin_adapters(),
            "codex",
        ),
    );
    let mut signals = Vec::new();
    other.process(
        b"\x1b]7501;state=working:app=antigravity\x07\x1b]7501;state=idle\x07",
        |signal| signals.push(signal),
    );
    assert!(signals.is_empty());
}

#[derive(Default)]
struct TurnRecorder(Mutex<Vec<TurnSignal>>);

impl SessionNotifier for TurnRecorder {
    fn notify_waiting_input(&self, _session_id: &str) {}
    fn notify_session_exited(&self, _session_id: &str, _exit_code: i32) {}
    fn cleanup_session(&self, _session_id: &str) {}
    fn notify_turn_signal(&self, _session_id: &str, signal: TurnSignal) {
        self.0.lock().unwrap().push(signal);
    }
}

fn replay_codex_output(bytes: &[u8], reports_turns: bool) -> Vec<TurnSignal> {
    let recorder = Arc::new(TurnRecorder::default());
    let machine = osc_fallback_state_machine(
        Arc::new(Mutex::new(SessionStatus::Initializing)),
        Arc::new(Mutex::new(None)),
        recorder.clone(),
        reports_turns,
    );
    let registry = cc_cli_adapters::CliToolRegistry::with_builtin_adapters();
    let mut detector = osc_state_detect::OscStateDetector::new().with_osc7501_scope(
        osc_state_detect::Osc7501Scope::for_cli_tool(&registry, "codex"),
    );
    for chunk in bytes.chunks(7) {
        detector.process(chunk, |signal| apply_osc_signal(&machine, "cx", signal));
    }
    let signals = recorder.0.lock().unwrap().clone();
    signals
}

/// 本进程没有编排状态机（桌面当宿主、PTY 在 daemon）：Codex 自报的开始 / 完成 / 打断要转给
/// 桌面，打断不能当成完成；没声明终端状态的 CLI 不转。
#[test]
fn codex_turns_are_forwarded_without_an_orchestrator_machine() {
    let output = b"\x1b]7501;state=idle:app=codex\x07\x1b]7501;state=working:app=codex\x07text\
\x1b]7501;state=done:app=codex\x07\x1b]7501;state=idle:app=codex\x07\
\x1b]7501;state=working:app=codex\x07\x1b]7501;state=idle:app=codex\x07";
    assert_eq!(
        replay_codex_output(output, true),
        vec![
            TurnSignal::Started,
            TurnSignal::Ended,
            TurnSignal::Started,
            TurnSignal::Interrupted
        ]
    );
    assert!(replay_codex_output(output, false).is_empty());
}

/// 手动：`CODEX_PTY_DUMP=<真实 Codex 的 PTY 原始输出> cargo test … -- --ignored --nocapture`
#[test]
#[ignore = "needs a recorded Codex PTY dump"]
fn replay_recorded_codex_pty_dump() {
    let path = std::env::var("CODEX_PTY_DUMP").expect("CODEX_PTY_DUMP");
    let signals = replay_codex_output(&std::fs::read(path).unwrap(), true);
    println!("signals: {signals:?}");
    assert!(signals.contains(&TurnSignal::Started));
}
