use super::*;

fn fill(limiter: &RestRateLimiter, endpoint: RestEndpoint, now: Instant) -> usize {
    (0..1000)
        .take_while(|_| limiter.check_at(endpoint, now))
        .count()
}

#[test]
fn launch_task_keeps_strict_limit() {
    let limiter = RestRateLimiter::new();
    assert_eq!(fill(&limiter, RestEndpoint::LaunchTask, Instant::now()), 20);
}

#[test]
fn hook_endpoints_get_higher_limit() {
    let limiter = RestRateLimiter::new();
    let now = Instant::now();
    for endpoint in [
        RestEndpoint::SessionStarted,
        RestEndpoint::MemoryRecall,
        RestEndpoint::PlanTag,
    ] {
        assert_eq!(fill(&limiter, endpoint, now), 120, "{endpoint:?}");
    }
}

#[test]
fn endpoints_do_not_starve_each_other() {
    let limiter = RestRateLimiter::new();
    let now = Instant::now();
    assert_eq!(fill(&limiter, RestEndpoint::SessionStarted, now), 120);
    // session-started 打满后，memory/recall 与 launch-task 仍各有完整额度。
    assert!(limiter.check_at(RestEndpoint::MemoryRecall, now));
    assert!(limiter.check_at(RestEndpoint::LaunchTask, now));
    assert!(!limiter.check_at(RestEndpoint::SessionStarted, now));
}

#[test]
fn window_slides() {
    let limiter = RestRateLimiter::new();
    let start = Instant::now();
    assert_eq!(fill(&limiter, RestEndpoint::LaunchTask, start), 20);
    assert!(!limiter.check_at(RestEndpoint::LaunchTask, start + Duration::from_secs(9)));
    assert!(limiter.check_at(RestEndpoint::LaunchTask, start + RATE_LIMIT_WINDOW));
}
