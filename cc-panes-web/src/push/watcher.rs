//! 服务端会话状态跃迁检测（纯逻辑，便于单测）。
//!
//! 终端后端没有给 web 进程推送状态事件流（`WsEmitter` 只转发输出 / 退出给已订阅的 WS），
//! 所以推送侧定时拉 `get_all_status()` 快照，逐会话比对相位：
//! - 忙（thinking / toolRunning / compacting / active / initializing）→ idle：一轮做完。
//!   太短的轮次（< `MIN_TURN`）不提醒——多半是 /clear、斜杠命令之类。
//! - 任意 → waitingInput：需要输入 / 审批。
//! - 任意 → exited：进程退出（带退出码）；→ error：出错。
//!
//! 节流：同一会话 `REPEAT_WINDOW` 内只提醒一次，退出 / 出错不受限（终止性，只会来一次）；
//! 空闲 ↔ 等输入来回抖（不经过「忙」）时，`FLAP_WINDOW` 内只算第一次。
//! 推给谁、合并限流见 `policy`。
//!
//! 旧会话不报（「很多旧会话也在弹」）：
//! - **陈旧守卫**：跃迁时会话最后一次输出已超过 `STALE_OUTPUT`（或从没有输出时间）→ 只记账不提醒。
//!   常见来源：daemon 重连 / GC 回收长期闲置的 PTY、孤儿清扫、状态被重置，这些都不是「刚发生的事」；
//! - **轮询断档**：两次快照间隔超过 `MAX_GAP`（机器睡眠、进程挂起、daemon 断开后恢复）→ 全部重新记基线；
//! - 第一次见到、或从快照里消失后又出现的会话：只记基线。
//!
//! 第一次看到的会话只记基线，不提醒（服务重启后不补发旧状态）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cc_panes_core::services::terminal_service::{SessionStatus, SessionStatusInfo};

pub const MIN_TURN: Duration = Duration::from_secs(30);
pub const REPEAT_WINDOW: Duration = Duration::from_secs(60);
/// 空闲 → 等输入（没经过「忙」）再次提醒的最短间隔。
pub const FLAP_WINDOW: Duration = Duration::from_secs(600);
/// 跃迁时最后一次输出早于这么久 → 视为旧会话，不提醒。
pub const STALE_OUTPUT: Duration = Duration::from_secs(30 * 60);
/// 两次快照间隔超过这么久 → 断档，全部重新记基线。
pub const MAX_GAP: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushEventKind {
    TurnFinished,
    NeedsInput,
    Exited(Option<i32>),
    Failed,
}

impl PushEventKind {
    /// 通知正文（中文短句）。
    pub fn body(&self) -> String {
        match self {
            PushEventKind::TurnFinished => "做完了".to_string(),
            PushEventKind::NeedsInput => "需要你输入".to_string(),
            PushEventKind::Exited(Some(code)) => format!("已退出（{code}）"),
            PushEventKind::Exited(None) => "已退出".to_string(),
            PushEventKind::Failed => "出错了".to_string(),
        }
    }

    /// 给 App 的分类（与 iOS 端设置里的开关对应）。
    pub fn category(&self) -> &'static str {
        match self {
            PushEventKind::TurnFinished => "finished",
            PushEventKind::NeedsInput => "waiting",
            PushEventKind::Exited(_) | PushEventKind::Failed => "exited",
        }
    }

    fn terminal(&self) -> bool {
        matches!(self, PushEventKind::Exited(_) | PushEventKind::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushEvent {
    pub session_id: String,
    pub kind: PushEventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Busy,
    Idle,
    Waiting,
    Exited,
    Failed,
}

fn phase_of(info: &SessionStatusInfo) -> Phase {
    if info.exit_code.is_some() {
        return Phase::Exited;
    }
    match info.status {
        SessionStatus::Idle => Phase::Idle,
        SessionStatus::WaitingInput => Phase::Waiting,
        SessionStatus::Exited => Phase::Exited,
        SessionStatus::Error => Phase::Failed,
        _ => Phase::Busy,
    }
}

#[derive(Debug)]
struct Tracked {
    phase: Phase,
    busy_since: Option<Instant>,
    last_notified: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct TransitionTracker {
    sessions: HashMap<String, Tracked>,
    last_observed: Option<Instant>,
}

/// 会话最后一次输出距 `now_ms` 是否已超过 `STALE_OUTPUT`（0 = 不知道 → 当旧的）。
fn stale(info: &SessionStatusInfo, now_ms: u64) -> bool {
    info.last_output_at == 0
        || now_ms.saturating_sub(info.last_output_at) > STALE_OUTPUT.as_millis() as u64
}

impl TransitionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂一次全量快照，返回应提醒的事件。消失的会话被遗忘。`now_ms` = 当前墙钟毫秒（与 `last_output_at` 同口径）。
    pub fn observe(
        &mut self,
        now: Instant,
        now_ms: u64,
        statuses: &[SessionStatusInfo],
    ) -> Vec<PushEvent> {
        if self
            .last_observed
            .is_some_and(|at| now.duration_since(at) > MAX_GAP)
        {
            self.sessions.clear();
        }
        self.last_observed = Some(now);
        let mut events = Vec::new();
        let mut seen = std::collections::HashSet::with_capacity(statuses.len());
        for info in statuses {
            seen.insert(info.session_id.as_str());
            let phase = phase_of(info);
            let Some(tracked) = self.sessions.get_mut(&info.session_id) else {
                self.sessions.insert(
                    info.session_id.clone(),
                    Tracked {
                        phase,
                        busy_since: (phase == Phase::Busy).then_some(now),
                        last_notified: None,
                    },
                );
                continue;
            };
            if tracked.phase == phase {
                continue;
            }
            let stale = stale(info, now_ms);
            let previous = tracked.phase;
            let busy_since = tracked.busy_since.take();
            tracked.phase = phase;
            if phase == Phase::Busy {
                tracked.busy_since = Some(now);
                continue;
            }
            if stale {
                continue;
            }
            let kind = match phase {
                Phase::Idle => {
                    // 只有「忙 → 空闲」且轮次够长才算一轮做完（等输入 → 空闲 = 用户拒了 / 取消）
                    let long_enough = previous == Phase::Busy
                        && busy_since.is_some_and(|at| now.duration_since(at) >= MIN_TURN);
                    if !long_enough {
                        continue;
                    }
                    PushEventKind::TurnFinished
                }
                Phase::Waiting => {
                    // 空闲 ↔ 等输入抖动（不经过「忙」）：上次提醒后 FLAP_WINDOW 内不再报
                    let flapping = previous == Phase::Idle
                        && tracked
                            .last_notified
                            .is_some_and(|at| now.duration_since(at) < FLAP_WINDOW);
                    if flapping {
                        continue;
                    }
                    PushEventKind::NeedsInput
                }
                Phase::Exited => PushEventKind::Exited(info.exit_code),
                Phase::Failed => PushEventKind::Failed,
                Phase::Busy => unreachable!(),
            };
            let throttled = !kind.terminal()
                && tracked
                    .last_notified
                    .is_some_and(|at| now.duration_since(at) < REPEAT_WINDOW);
            if throttled {
                continue;
            }
            tracked.last_notified = Some(now);
            events.push(PushEvent {
                session_id: info.session_id.clone(),
                kind,
            });
        }
        self.sessions.retain(|id, _| seen.contains(id.as_str()));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试里的墙钟：与 `secs` 的 Instant 偏移一致（基准 = NOW_MS）。
    const NOW_MS: u64 = 10_000_000_000;

    fn info(id: &str, status: SessionStatus, exit_code: Option<i32>) -> SessionStatusInfo {
        info_at(id, status, exit_code, NOW_MS)
    }

    fn info_at(
        id: &str,
        status: SessionStatus,
        exit_code: Option<i32>,
        last_output_at: u64,
    ) -> SessionStatusInfo {
        let mut value = serde_json::json!({
            "sessionId": id,
            "status": status,
            "lastOutputAt": last_output_at,
            "pid": null,
            "updatedAt": 0,
        });
        if let Some(code) = exit_code {
            value["exitCode"] = code.into();
        }
        serde_json::from_value(value).expect("SessionStatusInfo")
    }

    fn secs(base: Instant, s: u64) -> Instant {
        base + Duration::from_secs(s)
    }

    #[test]
    fn first_sighting_is_baseline_only() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        assert!(tracker
            .observe(t0, NOW_MS, &[info("a", SessionStatus::WaitingInput, None)])
            .is_empty());
        assert!(tracker
            .observe(t0, NOW_MS, &[info("b", SessionStatus::Exited, Some(1))])
            .is_empty());
    }

    #[test]
    fn long_turn_finishing_notifies_short_turn_does_not() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Idle, None)]);
        tracker.observe(
            secs(t0, 1),
            NOW_MS,
            &[info("a", SessionStatus::Thinking, None)],
        );
        // 3 秒的轮次：不提醒（< MIN_TURN）
        assert!(tracker
            .observe(secs(t0, 4), NOW_MS, &[info("a", SessionStatus::Idle, None)])
            .is_empty());
        tracker.observe(
            secs(t0, 5),
            NOW_MS,
            &[info("a", SessionStatus::ToolRunning, None)],
        );
        let events = tracker.observe(
            secs(t0, 40),
            NOW_MS,
            &[info("a", SessionStatus::Idle, None)],
        );
        assert_eq!(
            events,
            vec![PushEvent {
                session_id: "a".into(),
                kind: PushEventKind::TurnFinished
            }]
        );
    }

    #[test]
    fn busy_substates_do_not_reset_turn_start() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        tracker.observe(
            secs(t0, 5),
            NOW_MS,
            &[info("a", SessionStatus::ToolRunning, None)],
        );
        tracker.observe(
            secs(t0, 9),
            NOW_MS,
            &[info("a", SessionStatus::Compacting, None)],
        );
        let events = tracker.observe(
            secs(t0, 32),
            NOW_MS,
            &[info("a", SessionStatus::Idle, None)],
        );
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn waiting_notifies_and_is_throttled_within_window() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        let events = tracker.observe(
            secs(t0, 2),
            NOW_MS,
            &[info("a", SessionStatus::WaitingInput, None)],
        );
        assert_eq!(events[0].kind, PushEventKind::NeedsInput);
        tracker.observe(
            secs(t0, 3),
            NOW_MS,
            &[info("a", SessionStatus::ToolRunning, None)],
        );
        // 60 秒内再次等输入：节流
        assert!(tracker
            .observe(
                secs(t0, 20),
                NOW_MS,
                &[info("a", SessionStatus::WaitingInput, None)]
            )
            .is_empty());
        tracker.observe(
            secs(t0, 21),
            NOW_MS,
            &[info("a", SessionStatus::ToolRunning, None)],
        );
        let events = tracker.observe(
            secs(t0, 70),
            NOW_MS,
            &[info("a", SessionStatus::WaitingInput, None)],
        );
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn idle_waiting_flapping_is_ignored() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        assert_eq!(
            tracker
                .observe(
                    secs(t0, 1),
                    NOW_MS,
                    &[info("a", SessionStatus::WaitingInput, None)]
                )
                .len(),
            1
        );
        // 不经过「忙」来回抖：REPEAT_WINDOW 过了也不报
        for step in 0..10u64 {
            let at = 30 + step * 30;
            tracker.observe(
                secs(t0, at),
                NOW_MS,
                &[info("a", SessionStatus::Idle, None)],
            );
            assert!(tracker
                .observe(
                    secs(t0, at + 15),
                    NOW_MS,
                    &[info("a", SessionStatus::WaitingInput, None)]
                )
                .is_empty());
        }
        // 真正又忙了一轮再等输入：报
        tracker.observe(
            secs(t0, 340),
            NOW_MS,
            &[info("a", SessionStatus::Thinking, None)],
        );
        assert_eq!(
            tracker
                .observe(
                    secs(t0, 350),
                    NOW_MS,
                    &[info("a", SessionStatus::WaitingInput, None)]
                )
                .len(),
            1
        );
    }

    #[test]
    fn waiting_to_idle_is_not_a_finished_turn() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::WaitingInput, None)]);
        assert!(tracker
            .observe(
                secs(t0, 100),
                NOW_MS,
                &[info("a", SessionStatus::Idle, None)]
            )
            .is_empty());
    }

    #[test]
    fn exit_always_notifies_with_code() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        tracker.observe(
            secs(t0, 1),
            NOW_MS,
            &[info("a", SessionStatus::WaitingInput, None)],
        );
        // 刚提醒过等输入，退出仍要提醒
        let events = tracker.observe(
            secs(t0, 2),
            NOW_MS,
            &[info("a", SessionStatus::Exited, Some(1))],
        );
        assert_eq!(events[0].kind, PushEventKind::Exited(Some(1)));
        assert_eq!(events[0].kind.body(), "已退出（1）");
        // 退出后不再重复
        assert!(tracker
            .observe(
                secs(t0, 3),
                NOW_MS,
                &[info("a", SessionStatus::Exited, Some(1))]
            )
            .is_empty());
    }

    #[test]
    fn vanished_sessions_are_forgotten() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        tracker.observe(secs(t0, 1), NOW_MS, &[]);
        // 再出现视为新会话：只记基线
        assert!(tracker
            .observe(
                secs(t0, 60),
                NOW_MS,
                &[info("a", SessionStatus::Idle, None)]
            )
            .is_empty());
    }

    #[test]
    fn stale_sessions_never_notify() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        let old = NOW_MS - STALE_OUTPUT.as_millis() as u64 - 1_000;
        // 很久没输出的「忙」会话（状态卡住）被 daemon 重置为空闲 / 回收退出：不报
        tracker.observe(
            t0,
            NOW_MS,
            &[info_at("a", SessionStatus::Thinking, None, old)],
        );
        tracker.observe(t0, NOW_MS, &[info_at("b", SessionStatus::Idle, None, old)]);
        assert!(tracker
            .observe(
                secs(t0, 40),
                NOW_MS,
                &[
                    info_at("a", SessionStatus::Idle, None, old),
                    info_at("b", SessionStatus::Exited, Some(1), old)
                ]
            )
            .is_empty());
        // 没有输出时间（0）也当旧的
        tracker.observe(
            secs(t0, 41),
            NOW_MS,
            &[info_at("c", SessionStatus::Idle, None, 0)],
        );
        assert!(tracker
            .observe(
                secs(t0, 42),
                NOW_MS,
                &[info_at("c", SessionStatus::WaitingInput, None, 0)]
            )
            .is_empty());
    }

    #[test]
    fn poll_gap_rebaselines_everything() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        // 机器睡了 / daemon 断开很久：恢复后的第一张快照只记基线
        let after = secs(t0, MAX_GAP.as_secs() + 600);
        assert!(tracker
            .observe(after, NOW_MS, &[info("a", SessionStatus::Idle, None)])
            .is_empty());
        assert!(
            tracker
                .observe(
                    after + Duration::from_secs(3),
                    NOW_MS,
                    &[info("a", SessionStatus::WaitingInput, None)]
                )
                .len()
                == 1
        );
    }

    #[test]
    fn briefly_vanished_session_reappearing_is_baseline_not_event() {
        let mut tracker = TransitionTracker::new();
        let t0 = Instant::now();
        tracker.observe(t0, NOW_MS, &[info("a", SessionStatus::Thinking, None)]);
        // daemon 重连时一张空快照
        tracker.observe(secs(t0, 3), NOW_MS, &[]);
        assert!(tracker
            .observe(
                secs(t0, 40),
                NOW_MS,
                &[info("a", SessionStatus::Exited, Some(1))]
            )
            .is_empty());
    }

    #[test]
    fn bodies_are_chinese_short_text() {
        assert_eq!(PushEventKind::TurnFinished.body(), "做完了");
        assert_eq!(PushEventKind::NeedsInput.body(), "需要你输入");
        assert_eq!(PushEventKind::Exited(None).body(), "已退出");
        assert_eq!(PushEventKind::Failed.category(), "exited");
    }
}
