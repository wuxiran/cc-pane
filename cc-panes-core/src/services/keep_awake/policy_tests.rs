use super::*;

const GRACE: Duration = Duration::from_secs(60);
const BACKOFF: Duration = Duration::from_secs(600);

fn policy() -> KeepAwakePolicy {
    KeepAwakePolicy::new(GRACE, BACKOFF)
}

#[test]
fn tally_sums_sources_independently() {
    let mut tally = ActivityTally::default();
    tally.set("pty", 2);
    tally.set("acp", 1);
    assert_eq!(tally.total(), 3);
    tally.set("pty", 0);
    assert_eq!(tally.total(), 1);
    tally.set("acp", 0);
    assert_eq!(tally.total(), 0);
}

#[test]
fn acquires_once_while_busy() {
    let mut p = policy();
    let t0 = Instant::now();
    assert_eq!(p.evaluate(true, 1, t0), KeepAwakeAction::Acquire);
    assert_eq!(
        p.evaluate(true, 3, t0 + Duration::from_secs(5)),
        KeepAwakeAction::None
    );
    assert!(p.held());
}

#[test]
fn idle_does_not_acquire() {
    let mut p = policy();
    assert_eq!(p.evaluate(true, 0, Instant::now()), KeepAwakeAction::None);
    assert!(!p.held());
}

#[test]
fn releases_only_after_grace() {
    let mut p = policy();
    let t0 = Instant::now();
    p.evaluate(true, 1, t0);
    let idle = t0 + Duration::from_secs(10);
    assert_eq!(p.evaluate(true, 0, idle), KeepAwakeAction::None);
    assert_eq!(
        p.evaluate(true, 0, idle + Duration::from_secs(59)),
        KeepAwakeAction::None
    );
    assert_eq!(p.evaluate(true, 0, idle + GRACE), KeepAwakeAction::Release);
    assert!(!p.held());
    assert_eq!(p.evaluate(true, 0, idle + GRACE * 2), KeepAwakeAction::None);
}

#[test]
fn busy_within_grace_keeps_same_hold_and_restarts_timer() {
    let mut p = policy();
    let t0 = Instant::now();
    p.evaluate(true, 1, t0);
    p.evaluate(true, 0, t0 + Duration::from_secs(1));
    assert_eq!(
        p.evaluate(true, 1, t0 + Duration::from_secs(50)),
        KeepAwakeAction::None
    );
    // 计时从第二次转空闲重新算
    let idle2 = t0 + Duration::from_secs(55);
    assert_eq!(p.evaluate(true, 0, idle2), KeepAwakeAction::None);
    assert_eq!(
        p.evaluate(true, 0, idle2 + Duration::from_secs(30)),
        KeepAwakeAction::None
    );
    assert_eq!(p.evaluate(true, 0, idle2 + GRACE), KeepAwakeAction::Release);
}

#[test]
fn disabling_releases_immediately() {
    let mut p = policy();
    let t0 = Instant::now();
    p.evaluate(true, 2, t0);
    assert_eq!(p.evaluate(false, 2, t0), KeepAwakeAction::Release);
    assert_eq!(p.evaluate(false, 2, t0), KeepAwakeAction::None);
    assert_eq!(p.evaluate(true, 2, t0), KeepAwakeAction::Acquire);
}

#[test]
fn failed_acquire_backs_off() {
    let mut p = policy();
    let t0 = Instant::now();
    assert_eq!(p.evaluate(true, 1, t0), KeepAwakeAction::Acquire);
    p.acquire_failed(t0);
    assert!(!p.held());
    assert_eq!(
        p.evaluate(true, 1, t0 + Duration::from_secs(5)),
        KeepAwakeAction::None
    );
    assert_eq!(p.evaluate(true, 1, t0 + BACKOFF), KeepAwakeAction::Acquire);
    p.acquire_succeeded();
    assert!(p.held());
}

#[test]
fn re_enabling_clears_backoff() {
    let mut p = policy();
    let t0 = Instant::now();
    p.evaluate(true, 1, t0);
    p.acquire_failed(t0);
    p.evaluate(false, 1, t0);
    assert_eq!(
        p.evaluate(true, 1, t0 + Duration::from_secs(1)),
        KeepAwakeAction::Acquire
    );
}
