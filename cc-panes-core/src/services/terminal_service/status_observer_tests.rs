use super::*;
use std::sync::atomic::AtomicUsize;

#[derive(Default)]
struct CountingNotifier {
    waiting: AtomicUsize,
}

impl SessionNotifier for CountingNotifier {
    fn notify_waiting_input(&self, _session_id: &str) {
        self.waiting.fetch_add(1, Ordering::SeqCst);
    }
    fn notify_session_exited(&self, _session_id: &str, _exit_code: i32) {}
    fn cleanup_session(&self, _session_id: &str) {}
}

#[derive(Default)]
struct RecordingEmitter {
    events: Mutex<Vec<(String, serde_json::Value)>>,
}

impl EventEmitter for RecordingEmitter {
    fn emit(&self, event: &str, payload: serde_json::Value) -> anyhow::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push((event.to_string(), payload));
        Ok(())
    }
}

fn observer(
    notifier: Arc<CountingNotifier>,
    emitter: Arc<RecordingEmitter>,
    status: Arc<Mutex<SessionStatus>>,
) -> StatusObserver {
    StatusObserver::new(StatusObserverDeps {
        cli_tool: CliTool::None,
        pid: 42,
        emitter,
        notifier,
        status,
        hook_updated_at: Arc::new(Mutex::new(None)),
        last_output_at: Arc::new(Mutex::new(Instant::now())),
        output_flow: Arc::new(OutputFlowGate::new()),
        state_machine: Arc::new(Mutex::new(None)),
        osc_progress_store: Arc::default(),
        resource_policy_store: Arc::default(),
        job_memory_store: Arc::default(),
        status_source_store: Arc::default(),
        runtime_kind: "local".to_string(),
        wsl_distro: None,
    })
}

#[test]
fn strong_prompt_notifies_once_and_emits_after_send() {
    let notifier = Arc::new(CountingNotifier::default());
    let emitter = Arc::new(RecordingEmitter::default());
    let status = Arc::new(Mutex::new(SessionStatus::Active));
    let mut observer = observer(notifier.clone(), emitter.clone(), status.clone());
    let watch = ReaderIoWatch::new();
    let ctx = ObserverCtx::new("s1", &watch);

    observer.on_chunk(&ctx, "Apply changes? [Y/n]");
    assert_eq!(*status.lock().unwrap(), SessionStatus::WaitingInput);
    assert_eq!(notifier.waiting.load(Ordering::SeqCst), 1);
    // 状态事件只在 after_send 发出：前端先拿到输出，再拿到状态。
    assert!(emitter.events.lock().unwrap().is_empty());

    observer.after_send(&ctx);
    {
        let events = emitter.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, EV::TERMINAL_STATUS);
        assert_eq!(events[0].1["sessionId"], "s1");
        assert_eq!(events[0].1["pid"], 42);
    }

    // 同一状态的重复帧：不再通知；2s 节流内也不再发事件。
    observer.on_chunk(&ctx, "Apply changes? [Y/n]");
    observer.after_send(&ctx);
    assert_eq!(notifier.waiting.load(Ordering::SeqCst), 1);
    assert_eq!(emitter.events.lock().unwrap().len(), 1);
}

#[test]
fn weak_prompt_updates_status_without_notification() {
    let notifier = Arc::new(CountingNotifier::default());
    let emitter = Arc::new(RecordingEmitter::default());
    let status = Arc::new(Mutex::new(SessionStatus::Active));
    let mut observer = observer(notifier.clone(), emitter, status.clone());
    let watch = ReaderIoWatch::new();
    let ctx = ObserverCtx::new("s1", &watch);

    observer.on_chunk(&ctx, "user@host:~$ ");
    observer.after_send(&ctx);

    assert_eq!(*status.lock().unwrap(), SessionStatus::WaitingInput);
    assert_eq!(notifier.waiting.load(Ordering::SeqCst), 0);
}
