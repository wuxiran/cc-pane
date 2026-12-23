use super::super::chunk_state_machine::ChunkStateMachine;
use super::super::signal_observers::{OscFallbackInputs, OscStateObserver};
use super::*;
use crate::events::NoopNotifier;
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
    observer_with(
        notifier,
        emitter,
        status,
        ChunkStateMachine::new(Arc::default()),
    )
}

fn observer_with(
    notifier: Arc<CountingNotifier>,
    emitter: Arc<RecordingEmitter>,
    status: Arc<Mutex<SessionStatus>>,
    state_machine: Arc<ChunkStateMachine>,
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
        state_machine,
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

/// L1：同一 chunk 内 OSC observer 与状态 observer 必须看到同一台状态机。
/// 在两者之间把槽位换掉（模拟 daemon 交接 host term 时 detach），状态 observer
/// 仍沿用 OSC 阶段取到的快照；下一个 chunk 才看到新槽位。
#[test]
fn osc_and_status_observers_share_one_state_machine_snapshot_per_chunk() {
    let machine_a = Arc::new(crate::services::SessionStateMachine::new());
    let slot: Arc<Mutex<Option<Arc<crate::services::SessionStateMachine>>>> =
        Arc::new(Mutex::new(Some(machine_a.clone())));
    let shared = ChunkStateMachine::new(slot.clone());
    let status = Arc::new(Mutex::new(SessionStatus::Active));
    let hook_updated_at = Arc::new(Mutex::new(None));
    let status_sources: StatusSourceStore = Arc::default();
    let mut osc = OscStateObserver::new(
        osc_state_detect::Osc7501Scope::default(),
        shared.clone(),
        OscFallbackInputs {
            status: status.clone(),
            hook_updated_at: hook_updated_at.clone(),
            notifier: Arc::new(NoopNotifier),
            reports_turns: false,
        },
        Arc::default(),
        status_sources.clone(),
    );
    let notifier = Arc::new(CountingNotifier::default());
    let emitter = Arc::new(RecordingEmitter::default());
    let mut status_observer = observer_with(notifier.clone(), emitter, status, shared);
    let watch = ReaderIoWatch::new();
    let ctx = ObserverCtx::new("s1", &watch);

    // hook 标记 + 强等待提示同在一个 chunk。
    let chunk = "\x1b]777;notify;CCPanes;claude;prompt-before\x1b\\Apply changes? [Y/n]";
    osc.on_chunk(&ctx, chunk);
    assert!(
        machine_a.seconds_since_last_hook("s1").is_some(),
        "OSC observer must have fed machine A"
    );
    // 两个 observer 之间交接：A 被 detach。
    *slot.lock().unwrap() = None;
    status_observer.on_chunk(&ctx, chunk);

    let seen = status_observer
        .pending
        .as_ref()
        .and_then(|pending| pending.state_machine.clone())
        .expect("status observer must reuse the OSC-stage snapshot");
    assert!(Arc::ptr_eq(&seen, &machine_a));
    // 仍按 A 刚刷新的 hook 时间判为 hook 主导：不走 PTY 推断，不弹等待输入通知。
    assert_eq!(notifier.waiting.load(Ordering::SeqCst), 0);
    assert_eq!(status_sources.read().get("s1"), Some(&StatusSource::Hook));

    osc.after_send(&ctx);
    status_observer.after_send(&ctx);

    // 下一个 chunk 重新读槽位：不跨 chunk 持有已 detach 的 A。
    osc.on_chunk(&ctx, "more output");
    status_observer.on_chunk(&ctx, "more output");
    assert!(status_observer
        .pending
        .as_ref()
        .is_some_and(|pending| pending.state_machine.is_none()));
}
