use super::*;
use crate::services::terminal_service::SessionStatus;
use crate::utils::{AppError, AppResult};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Default)]
struct FakeInhibitor {
    acquired: AtomicUsize,
    live: Arc<AtomicUsize>,
    fail: AtomicBool,
}

struct FakeHold(Arc<AtomicUsize>);
impl InhibitorHold for FakeHold {}
impl Drop for FakeHold {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SleepInhibitor for FakeInhibitor {
    fn acquire(&self, _reason: &str) -> AppResult<Box<dyn InhibitorHold>> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppError::from("no inhibitor"));
        }
        self.acquired.fetch_add(1, Ordering::SeqCst);
        self.live.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeHold(self.live.clone())))
    }
}

fn sample(enabled: bool, sources: &[(&'static str, usize)]) -> KeepAwakeSample {
    KeepAwakeSample {
        enabled,
        sources: sources.to_vec(),
    }
}

fn service(fake: &Arc<FakeInhibitor>) -> KeepAwakeService {
    KeepAwakeService::with_policy(
        fake.clone(),
        KeepAwakePolicy::new(Duration::from_secs(60), Duration::from_secs(600)),
    )
}

#[test]
fn holds_while_any_source_busy_and_releases_after_grace() {
    let fake = Arc::new(FakeInhibitor::default());
    let svc = service(&fake);
    let t0 = Instant::now();
    svc.apply(&sample(true, &[("pty", 1)]), t0);
    svc.apply(&sample(true, &[("acp", 1)]), t0);
    assert_eq!(fake.acquired.load(Ordering::SeqCst), 1);
    assert_eq!(svc.status().busy_count, 2);

    // pty 空闲，acp 仍在跑：不放
    svc.apply(&sample(true, &[("pty", 0)]), t0 + Duration::from_secs(120));
    assert!(svc.status().holding);

    svc.apply(&sample(true, &[("acp", 0)]), t0 + Duration::from_secs(130));
    assert!(svc.status().holding);
    svc.apply(&sample(true, &[]), t0 + Duration::from_secs(190));
    assert!(!svc.status().holding);
    assert_eq!(fake.live.load(Ordering::SeqCst), 0);
}

#[test]
fn disabled_never_holds() {
    let fake = Arc::new(FakeInhibitor::default());
    let svc = service(&fake);
    svc.apply(&sample(false, &[("pty", 3)]), Instant::now());
    assert_eq!(fake.acquired.load(Ordering::SeqCst), 0);
    let status = svc.status();
    assert!(!status.enabled && !status.holding);
}

#[test]
fn acquire_failure_is_not_fatal_and_backs_off() {
    let fake = Arc::new(FakeInhibitor::default());
    fake.fail.store(true, Ordering::SeqCst);
    let svc = service(&fake);
    let t0 = Instant::now();
    assert_eq!(
        svc.apply(&sample(true, &[("pty", 1)]), t0),
        KeepAwakeAction::Acquire
    );
    assert!(!svc.status().holding);
    fake.fail.store(false, Ordering::SeqCst);
    assert_eq!(
        svc.apply(&sample(true, &[("pty", 1)]), t0 + Duration::from_secs(5)),
        KeepAwakeAction::None
    );
    svc.apply(&sample(true, &[("pty", 1)]), t0 + Duration::from_secs(600));
    assert!(svc.status().holding);
}

fn info(id: &str, status: SessionStatus) -> SessionStatusInfo {
    let mut value: SessionStatusInfo = serde_json::from_value(serde_json::json!({
        "sessionId": id,
        "status": "idle",
        "lastOutputAt": 0,
        "updatedAt": 0,
    }))
    .expect("session status info");
    value.status = status;
    value
}

#[test]
fn counts_only_busy_sessions() {
    let sessions = vec![
        info("a", SessionStatus::Thinking),
        info("b", SessionStatus::ToolRunning),
        info("c", SessionStatus::Idle),
        info("d", SessionStatus::WaitingInput),
        info("e", SessionStatus::Exited),
        info("f", SessionStatus::Compacting),
        info("g", SessionStatus::Initializing),
    ];
    assert_eq!(busy_session_count(&sessions), 3);
}

#[test]
fn status_serializes_camel_case() {
    let json = serde_json::to_value(KeepAwakeStatus {
        enabled: true,
        holding: false,
        busy_count: 2,
    })
    .unwrap();
    assert_eq!(json["busyCount"], 2);
}
