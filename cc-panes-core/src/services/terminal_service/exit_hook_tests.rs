use super::*;

type Log = Arc<Mutex<Vec<String>>>;

struct ExitedProcess;
impl PtyProcess for ExitedProcess {
    fn resize(&self, _: u16, _: u16) -> Result<()> {
        Ok(())
    }
    fn pid(&self) -> u32 {
        42
    }
    fn kill(&self) -> Result<()> {
        Ok(())
    }
    fn wait(&self) -> Result<std::process::ExitStatus> {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;
        Ok(std::process::ExitStatus::from_raw(0))
    }
}

/// 记录事件名；收到 terminal-exit 时顺便记下那一刻冷回放抑制表里有没有本会话。
struct LogEmitter {
    log: Log,
    suppressed: Option<Arc<Mutex<HashMap<String, Instant>>>>,
}
impl EventEmitter for LogEmitter {
    fn emit(&self, event: &str, _payload: serde_json::Value) -> anyhow::Result<()> {
        let mut entry = format!("emit:{event}");
        if event == EV::TERMINAL_EXIT {
            if let Some(suppressed) = self.suppressed.as_ref() {
                let hit = suppressed.lock().unwrap().contains_key("s1");
                entry.push_str(&format!(":suppressed={hit}"));
            }
        }
        self.log.lock().unwrap().push(entry);
        Ok(())
    }
}

struct RecordingHook {
    name: &'static str,
    log: Log,
    paste_ready: Arc<AtomicBool>,
}
impl RecordingHook {
    fn record(&self, phase: &str, ctx: &ExitCtx<'_>) {
        let paste = self.paste_ready.load(Ordering::Acquire);
        self.log.lock().unwrap().push(format!(
            "{}:{phase}:{}:{}:paste={paste}",
            self.name, ctx.session_id, ctx.exit_code
        ));
    }
}
impl ExitHook for RecordingHook {
    fn name(&self) -> &'static str {
        "RecordingHook"
    }

    fn on_drained(&mut self, ctx: &ExitCtx<'_>) {
        self.record("drained", ctx);
    }
    fn before_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        self.record("before", ctx);
    }
    fn after_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        self.record("after", ctx);
    }
}

fn waiter(emitter: Arc<dyn EventEmitter>, log: &Log) -> ExitWaiter {
    let reader_log = log.clone();
    let batch_log = log.clone();
    ExitWaiter {
        session_id: "s1".to_string(),
        process: Arc::new(ExitedProcess),
        pid: 42,
        reader_thread: std::thread::spawn(move || reader_log.lock().unwrap().push("reader".into())),
        batch_thread: std::thread::spawn(move || batch_log.lock().unwrap().push("batcher".into())),
        sink: Arc::new(output_sink::EventEmitterSink::new(emitter)),
        exit_code: Arc::new(Mutex::new(None)),
        output_flow: Arc::new(OutputFlowGate::new()),
        hooks: Vec::new(),
    }
}

#[test]
fn hooks_run_by_phase_in_vec_order_around_exit_event() {
    let log: Log = Arc::default();
    let paste_ready = Arc::new(AtomicBool::new(true));
    let emitter = Arc::new(LogEmitter {
        log: log.clone(),
        suppressed: None,
    });
    let mut waiter = waiter(emitter, &log);
    let exit_code = waiter.exit_code.clone();
    for name in ["a", "b"] {
        waiter.hooks.push(Box::new(RecordingHook {
            name,
            log: log.clone(),
            paste_ready: paste_ready.clone(),
        }));
    }
    // 与生产注册顺序一致：「标记已退出」是 on_drained 阶段最后一个钩子。
    waiter.hooks.push(Box::new(PasteReadyResetHook {
        paste_ready: paste_ready.clone(),
    }));
    waiter.spawn().unwrap().join().unwrap();

    let log = log.lock().unwrap().clone();
    // reader / batcher 的先后不确定，但都在钩子之前 join 完。
    assert_eq!(
        log[..2].iter().collect::<HashSet<_>>(),
        ["reader".to_string(), "batcher".to_string()]
            .iter()
            .collect()
    );
    assert_eq!(
        log[2..],
        [
            "a:drained:s1:0:paste=true",
            "b:drained:s1:0:paste=true",
            "a:before:s1:0:paste=false",
            "b:before:s1:0:paste=false",
            "emit:terminal-exit",
            "a:after:s1:0:paste=false",
            "b:after:s1:0:paste=false",
        ]
        .map(String::from)
    );
    assert_eq!(*exit_code.lock().unwrap(), Some(0));
}

#[test]
fn resume_failure_is_suppressed_before_terminal_exit() {
    let log: Log = Arc::default();
    let suppressed: Arc<Mutex<HashMap<String, Instant>>> = Arc::default();
    let emitter: Arc<dyn EventEmitter> = Arc::new(LogEmitter {
        log: log.clone(),
        suppressed: Some(suppressed.clone()),
    });
    let output_buffer = Arc::new(Mutex::new(OutputBuffer::new(100, 1 << 16)));
    output_buffer
        .lock()
        .unwrap()
        .push("No conversation found with session ID: abc\n");
    let mut waiter = waiter(emitter.clone(), &log);
    let dir = tempfile::tempdir().unwrap();
    let app_paths = Arc::new(AppPaths::with_config_dir(dir.path().to_path_buf(), None));
    let db = crate::repository::Database::new(app_paths.database_path()).unwrap();
    let history = crate::repository::HistoryRepository::new(Arc::new(db));
    let id = history
        .add_with_pty_session(
            "launch", "p", "/p", "s1", "claude", "local", None, None, None, None, None, None, None,
            None, None, None,
        )
        .unwrap();
    history.update_session_id(id, "abc").unwrap();
    waiter.hooks.push(Box::new(ResumeForensicsHook {
        app_paths,
        resume_id: "abc".into(),
        cli_tool_id: "claude".into(),
        command_line: "claude --resume abc".into(),
        spawned_at: Instant::now(),
        output_buffer,
        cold_replay_suppressed: suppressed.clone(),
        emitter,
    }));
    waiter.spawn().unwrap().join().unwrap();

    let row = history.find_by_pty_session_id("s1").unwrap().unwrap();
    assert_eq!(row.launch_status.as_deref(), Some("failed"));
    assert_eq!(row.resume_session_id.as_deref(), Some("abc"));
    assert_eq!(
        row.failure_reason.as_deref(),
        Some("resumeLaunchFailed: resumeId=abc, matchedPattern=no conversation found, exitCode=0")
    );
    let log = log.lock().unwrap().clone();
    assert!(
        log.contains(&format!("emit:{}", EV::TERMINAL_LAUNCH_WARNING)),
        "{log:?}"
    );
    assert!(
        log.contains(&format!("emit:{}:suppressed=true", EV::TERMINAL_EXIT)),
        "{log:?}"
    );
}

/// on_drained 里 panic 的钩子（P11 隔离用例）。
struct PanicOnDrainedHook;
impl ExitHook for PanicOnDrainedHook {
    fn name(&self) -> &'static str {
        "PanicOnDrainedHook"
    }

    fn on_drained(&mut self, _ctx: &ExitCtx<'_>) {
        panic!("exit hook boom");
    }
    fn before_exit_event(&mut self, _ctx: &ExitCtx<'_>) {
        unreachable!("a hook that panicked must not run its later phases");
    }
}

#[test]
fn panicking_exit_hook_does_not_suppress_terminal_exit_or_other_hooks() {
    let log: Log = Arc::default();
    let paste_ready = Arc::new(AtomicBool::new(true));
    let emitter = Arc::new(LogEmitter {
        log: log.clone(),
        suppressed: None,
    });
    let mut waiter = waiter(emitter, &log);
    waiter.hooks.push(Box::new(PanicOnDrainedHook));
    waiter.hooks.push(Box::new(RecordingHook {
        name: "a",
        log: log.clone(),
        paste_ready: paste_ready.clone(),
    }));
    waiter.hooks.push(Box::new(PasteReadyResetHook {
        paste_ready: paste_ready.clone(),
    }));
    // 等待线程本身不能 panic：join 成功即说明 panic 被隔离在钩子内。
    waiter.spawn().unwrap().join().unwrap();

    let log = log.lock().unwrap().clone();
    assert_eq!(
        log[2..],
        [
            "a:drained:s1:0:paste=true",
            "a:before:s1:0:paste=false",
            "emit:terminal-exit",
            "a:after:s1:0:paste=false",
        ]
        .map(String::from)
    );
    assert!(!paste_ready.load(Ordering::Acquire));
}

#[test]
fn error_is_only_evidence_with_an_observed_nonzero_exit() {
    let text = "task complete, 0 errors";
    assert_eq!(resume_failure_pattern(text, Some(0)), None);
    assert_eq!(resume_failure_pattern(text, None), None);
    assert_eq!(
        resume_failure_pattern("error: abort", Some(1)),
        Some("error")
    );
    assert_eq!(
        resume_failure_pattern("cannot resume: error", Some(0)),
        Some("cannot resume")
    );
}
