//! 状态推导（docs/118 §5）：不存，按会话实时算。纯函数，单测覆盖每条规则。
//!
//! 优先级（取第一个命中）：
//! 1. 生命周期 done / archived → 完成 / 归档
//! 2. 在「稍后提醒」期内 → 搁置
//! 3. 任一当前段会话 `waitingInput` → 需要你 · 等回复 / 等授权
//! 4. 任一当前段会话 `error`，或非零退出 → 需要你 · 报错
//! 5. 一轮从忙变闲、且用户还没看过 → 需要你 · 待验收
//! 6. 任一当前段会话在忙 → 在跑
//! 7. 其余 → 搁置
//!
//! 父任务再叠一层子任务汇总（[`aggregate_parent`]）：任一子任务需要你，父任务也亮。
use crate::models::workbench::{
    NeedsYouKind, ThreadNeedsYou, WorkbenchLifecycle, WorkbenchSessionRole, WorkbenchState,
    WorkbenchTask, WorkbenchTaskSession,
};
use crate::services::terminal_service::{SessionStatus, StatusSource};
use chrono::{DateTime, Utc};

/// 一条会话此刻的终端状态（来自 `TerminalBackend::get_all_status`）。
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSessionStatus {
    pub status: SessionStatus,
    pub exit_code: Option<i32>,
    /// 状态最近一次更新的 epoch 毫秒
    pub updated_at_ms: u64,
    /// 正在等授权的工具名（ToolRunning 卡在权限确认时 hook 会带）
    pub tool_name: Option<String>,
    /// 状态是谁报的；`None` = 未知（旧 daemon / 还没有信号）
    pub source: Option<StatusSource>,
}

/// 推导结果。
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedState {
    pub state: WorkbenchState,
    pub needs_you: Option<ThreadNeedsYou>,
}

/// 推导所需的一段会话：存储行 + 此刻的终端状态（会话已不在则为 `None`）。
pub struct SessionView<'a> {
    pub row: &'a WorkbenchTaskSession,
    pub live: Option<&'a LiveSessionStatus>,
}

pub fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

fn later(a: Option<&str>, b: Option<&str>) -> bool {
    match (a.and_then(parse_time), b.and_then(parse_time)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

fn ms_to_rfc3339(ms: u64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms as i64)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn is_busy(status: SessionStatus) -> bool {
    status.is_busy() || status == SessionStatus::Initializing
}

/// 非零退出是否算「报错」：用户关标签 / kill 的合成码（-1）与信号退出（>128）不算。
pub fn is_error_exit(code: Option<i32>) -> bool {
    matches!(code, Some(code) if code > 0 && code <= 128)
}

fn needs_since(view: &SessionView<'_>) -> String {
    view.row
        .needs_since
        .clone()
        .or_else(|| view.live.map(|live| ms_to_rfc3339(live.updated_at_ms)))
        .unwrap_or_else(|| view.row.joined_at.clone())
}

fn needs(kind: NeedsYouKind, since: String, session_id: &str, question: &str) -> ThreadNeedsYou {
    ThreadNeedsYou {
        kind,
        question: question.to_string(),
        options: Vec::new(),
        since,
        session_id: Some(session_id.to_string()),
        from_child: None,
    }
}

/// 等输入的会话里，哪一种：卡在工具权限确认 = 等授权，其余 = 等回复。
fn waiting_kind(live: &LiveSessionStatus) -> NeedsYouKind {
    if live.tool_name.is_some() {
        NeedsYouKind::Permission
    } else {
        NeedsYouKind::Reply
    }
}

/// 待验收：一轮结束时间晚于用户最后一次看到它，且会话此刻不在忙。
/// 只看 main 会话：worker 一轮跑完是交给 leader 收的，不该来拉用户。
fn awaiting_review(view: &SessionView<'_>) -> bool {
    if view.row.role != WorkbenchSessionRole::Main {
        return false;
    }
    // 会话已经不在了（关了标签 / kill / 重启后没恢复）：窗格没了，结果留在摘要里，
    // 不再拿「待验收」拉人——否则关掉的会话会一直挂着「需要你」。
    let idle = match view.live {
        Some(live) => {
            matches!(live.status, SessionStatus::Idle)
                || (live.status == SessionStatus::Exited && !is_error_exit(live.exit_code))
        }
        None => false,
    };
    idle && later(
        view.row.last_turn_end_at.as_deref(),
        view.row.last_seen_at.as_deref(),
    )
}

/// 会话已经结束，且同一段对话（resume id 相同）被后来的会话续上了：它留下的「没看过 / 报错」
/// 已经没有窗格可看，用户面对的是续上的那个会话，再算进来就永远清不掉。
fn superseded(view: &SessionView<'_>, current: &[&SessionView<'_>]) -> bool {
    let ended = view
        .live
        .is_none_or(|live| live.status == SessionStatus::Exited);
    let Some(resume_id) = view.row.resume_id.as_deref().filter(|_| ended) else {
        return false;
    };
    current.iter().any(|other| {
        other.row.session_id != view.row.session_id
            && other.row.resume_id.as_deref() == Some(resume_id)
            && later(Some(&other.row.joined_at), Some(&view.row.joined_at))
    })
}

/// 单个任务自身（不看子任务）的状态。`question` 是摘要里「在等你什么」的原文。
pub fn derive_own_state(
    task: &WorkbenchTask,
    sessions: &[SessionView<'_>],
    question: &str,
    now: DateTime<Utc>,
) -> DerivedState {
    match task.lifecycle {
        WorkbenchLifecycle::Done => return plain(WorkbenchState::Done),
        WorkbenchLifecycle::Archived => return plain(WorkbenchState::Archived),
        WorkbenchLifecycle::Active => {}
    }
    if let Some(until) = task.snooze_until.as_deref().and_then(parse_time) {
        if until > now {
            return plain(WorkbenchState::Parked);
        }
    }
    let mut current: Vec<&SessionView<'_>> =
        sessions.iter().filter(|v| v.row.is_current()).collect();
    let all_current = current.clone();
    current.retain(|view| !superseded(view, &all_current));

    // 3. 等输入
    let waiting = current
        .iter()
        .filter_map(|view| {
            let live = view.live?;
            // 等授权（带工具名）、CLI 自报（hook）或画面强判据：真在等人。
            // 画面弱判据（刚 resume 回放的回复以问号结尾、TUI 底栏的 `>`）不算。
            // 来源未知（旧 daemon）时退回「一轮跑到一半停下来」——signals 只在从忙进入
            // 等输入时记 needs_since。
            let real = live.tool_name.is_some()
                || match live.source {
                    Some(StatusSource::Hook | StatusSource::Pty) => true,
                    Some(_) => false,
                    None => view.row.needs_since.is_some(),
                };
            (live.status == SessionStatus::WaitingInput && real).then(|| {
                needs(
                    waiting_kind(live),
                    needs_since(view),
                    &view.row.session_id,
                    question,
                )
            })
        })
        .min_by(|a, b| a.since.cmp(&b.since));
    if let Some(found) = waiting {
        return needs_you(found);
    }
    // 3'. 摘要里有具体问题、且 main 会话停在空闲：agent 问完就停了，在等你回复。
    if !question.trim().is_empty() {
        let asked = current
            .iter()
            .filter(|view| view.row.role == WorkbenchSessionRole::Main)
            .find(|view| {
                view.live
                    .is_some_and(|live| live.status == SessionStatus::Idle)
            });
        if let Some(view) = asked {
            let since = view
                .row
                .last_turn_end_at
                .clone()
                .unwrap_or_else(|| needs_since(view));
            return needs_you(needs(
                NeedsYouKind::Reply,
                since,
                &view.row.session_id,
                question,
            ));
        }
    }

    // 4. 报错 / 非零退出
    let errored = current
        .iter()
        .filter(|view| match view.live {
            Some(live) => {
                live.status == SessionStatus::Error
                    || (live.status == SessionStatus::Exited && is_error_exit(live.exit_code))
            }
            None => is_error_exit(view.row.exit_code),
        })
        .map(|view| {
            needs(
                NeedsYouKind::Error,
                needs_since(view),
                &view.row.session_id,
                question,
            )
        })
        .min_by(|a, b| a.since.cmp(&b.since));
    if let Some(found) = errored {
        return needs_you(found);
    }

    // 6 先于 5：还有会话在跑时，别的会话跑完一轮不算「待验收」，整件事仍在跑。
    if current
        .iter()
        .any(|view| view.live.is_some_and(|live| is_busy(live.status)))
    {
        return plain(WorkbenchState::Running);
    }

    // 5. 待验收
    let review = current
        .iter()
        .filter(|view| awaiting_review(view))
        .filter_map(|view| {
            view.row
                .last_turn_end_at
                .clone()
                .map(|since| needs(NeedsYouKind::Review, since, &view.row.session_id, question))
        })
        .min_by(|a, b| a.since.cmp(&b.since));
    if let Some(found) = review {
        return needs_you(found);
    }

    plain(WorkbenchState::Parked)
}

fn plain(state: WorkbenchState) -> DerivedState {
    DerivedState {
        state,
        needs_you: None,
    }
}

fn needs_you(value: ThreadNeedsYou) -> DerivedState {
    DerivedState {
        state: WorkbenchState::NeedsYou,
        needs_you: Some(value),
    }
}

/// 父任务叠加子任务：任一子任务需要你 → 父任务也需要你（同种类，标出是哪个子任务）；
/// 否则任一子任务在跑而父任务自身是搁置 → 在跑。完成 / 归档 / 稍后提醒的父任务不受影响。
pub fn aggregate_parent(
    own: DerivedState,
    task: &WorkbenchTask,
    children: &[(&str, &DerivedState)],
    now: DateTime<Utc>,
) -> DerivedState {
    if task.lifecycle != WorkbenchLifecycle::Active {
        return own;
    }
    if let Some(until) = task.snooze_until.as_deref().and_then(parse_time) {
        if until > now {
            return own;
        }
    }
    let child_need = children
        .iter()
        .filter_map(|(id, state)| state.needs_you.as_ref().map(|need| (*id, need)))
        .min_by(|(_, a), (_, b)| {
            a.kind
                .rank()
                .cmp(&b.kind.rank())
                .then(a.since.cmp(&b.since))
        });
    let own_rank = own.needs_you.as_ref().map(|need| need.kind.rank());
    if let Some((child_id, need)) = child_need {
        if own_rank.is_none_or(|rank| need.kind.rank() < rank) {
            let mut lifted = need.clone();
            lifted.from_child = Some(child_id.to_string());
            return needs_you(lifted);
        }
    }
    if own.state == WorkbenchState::Parked
        && children
            .iter()
            .any(|(_, state)| state.state == WorkbenchState::Running)
    {
        return plain(WorkbenchState::Running);
    }
    own
}
