//! Orchestrator REST 的分端点限流。
//!
//! 早期实现是一个全局桶（10 秒 20 次），launch-task、session I/O、通知以及
//! hook 驱动的 `session-started` / `memory/recall` / `plan/tag` 全挤在一起；
//! 10+ 个 agent 同时启动时 hook 请求互相饿死、一片 429。现在每个端点一个桶，
//! hook 端点给更高的额度，launch-task 仍维持严格上限。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 限流窗口（所有端点共用同一窗口长度，额度按端点区分）。
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(10);

/// 受限流保护的 REST 端点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RestEndpoint {
    LaunchTask,
    WriteToSession,
    SubmitToSession,
    KillSession,
    TriggerNotification,
    CcchanSay,
    MemoryRecall,
    SessionStarted,
    PlanTag,
    PlanSearch,
}

impl RestEndpoint {
    /// 每个窗口内允许的请求数。
    pub const fn limit(self) -> usize {
        match self {
            // hook 驱动：每个 agent 启动/每轮都会打，多 agent 并发时量大。
            Self::SessionStarted | Self::MemoryRecall | Self::PlanTag => 120,
            // 启动任务开销大，维持严格上限。
            Self::LaunchTask => 20,
            Self::WriteToSession
            | Self::SubmitToSession
            | Self::KillSession
            | Self::TriggerNotification
            | Self::CcchanSay
            | Self::PlanSearch => 20,
        }
    }
}

/// 按端点分桶的滑动窗口限流器。
#[derive(Debug, Default)]
pub struct RestRateLimiter {
    buckets: Mutex<HashMap<RestEndpoint, Vec<Instant>>>,
}

impl RestRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次请求；超出该端点额度返回 false。
    pub fn check(&self, endpoint: RestEndpoint) -> bool {
        self.check_at(endpoint, Instant::now())
    }

    fn check_at(&self, endpoint: RestEndpoint, now: Instant) -> bool {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let times = buckets.entry(endpoint).or_default();
        times.retain(|t| now.saturating_duration_since(*t) < RATE_LIMIT_WINDOW);
        if times.len() >= endpoint.limit() {
            return false;
        }
        times.push(now);
        true
    }
}

#[cfg(test)]
mod tests {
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
}
