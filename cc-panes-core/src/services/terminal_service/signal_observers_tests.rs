use super::*;
use crate::events::NoopNotifier;

fn ctx_watch() -> ReaderIoWatch {
    ReaderIoWatch::new()
}

#[test]
fn terminal_mode_observer_tracks_bracketed_paste() {
    let paste_ready = Arc::new(AtomicBool::new(false));
    let mut observer = TerminalModeObserver::new(paste_ready.clone());
    let watch = ctx_watch();
    let ctx = ObserverCtx::new("s1", &watch);

    // 序列跨 chunk 切断也要识别（检测器跨调用保留状态）。
    observer.on_chunk(&ctx, "prompt\x1b[?20");
    assert!(!paste_ready.load(Ordering::Acquire));
    observer.on_chunk(&ctx, "04h");
    assert!(paste_ready.load(Ordering::Acquire));
    observer.on_chunk(&ctx, "\x1b[?2004l");
    assert!(!paste_ready.load(Ordering::Acquire));
}

#[test]
fn osc_state_observer_records_progress_without_state_machine() {
    let progress: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>> = Arc::default();
    let sources: StatusSourceStore = Arc::default();
    let mut observer = OscStateObserver::new(
        osc_state_detect::Osc7501Scope::default(),
        super::super::chunk_state_machine::ChunkStateMachine::new(Arc::default()),
        OscFallbackInputs {
            status: Arc::new(Mutex::new(SessionStatus::Active)),
            hook_updated_at: Arc::new(Mutex::new(None)),
            notifier: Arc::new(NoopNotifier),
            reports_turns: false,
        },
        progress.clone(),
        sources.clone(),
    );
    let watch = ctx_watch();
    let ctx = ObserverCtx::new("s1", &watch);

    observer.on_chunk(&ctx, "\x1b]9;4;1;50\x1b\\");

    assert!(progress.read().contains_key("s1"));
    assert_eq!(sources.read().get("s1"), Some(&StatusSource::Hook));
}
