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
    /// Agent 对话在等审批。
    NeedsApproval,
    /// Agent 对话在等用户回答提问（没有待审批）。
    NeedsAnswer,
    Exited(Option<i32>),
    Failed,
}

impl PushEventKind {
    /// 通知正文（中文短句）。
    pub fn body(&self) -> String {
        match self {
            PushEventKind::TurnFinished => "做完了".to_string(),
            PushEventKind::NeedsInput => "需要你输入".to_string(),
            PushEventKind::NeedsApproval => "需要你审批".to_string(),
            PushEventKind::NeedsAnswer => "有问题等你回答".to_string(),
            PushEventKind::Exited(Some(code)) => format!("已退出（{code}）"),
            PushEventKind::Exited(None) => "已退出".to_string(),
            PushEventKind::Failed => "出错了".to_string(),
        }
    }

    /// 给 App 的分类（与 iOS 端设置里的开关对应）。
    pub fn category(&self) -> &'static str {
        match self {
            PushEventKind::TurnFinished => "finished",
            PushEventKind::NeedsInput
            | PushEventKind::NeedsApproval
            | PushEventKind::NeedsAnswer => "waiting",
            PushEventKind::Exited(_) | PushEventKind::Failed => "exited",
        }
    }

    /// 在等用户处理（输入 / 审批 / 回答）。
    pub fn waiting(&self) -> bool {
        self.category() == "waiting"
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
#[path = "watcher_tests.rs"]
mod tests;
