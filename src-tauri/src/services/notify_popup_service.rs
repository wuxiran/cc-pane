//! 通知卡片窗口（`notify-popup`）：卡片队列、「是否正盯着」判定、投递决策、单轮计时。
//!
//! 窗口生命周期（按需创建 / 无卡即销毁 / 定位）在 `notify_popup_window.rs`；
//! 本文件只放与 AppHandle 无关的状态和纯函数，便于单测。
//!
//! 数据流：
//! - `NotificationService` 在完成 / 失败 / 等待输入三类会话通知上调用 [`plan_delivery`]，
//!   决定走系统通知、卡片窗口，或两者。
//! - 卡片按会话去重（同一会话只留最新一张），存在本服务里；卡片窗口挂载时拉全量，
//!   之后由后端推送变化。
//! - 主窗口前端持续上报「哪些会话在哪个窗口里可见」（[`WatchEntry`]），配合窗口焦点
//!   判定「正盯着」：盯着就不弹，并在用户看到该会话时自动收起对应卡片。

use cc_panes_core::models::settings::NotificationDelivery;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const NOTIFY_POPUP_LABEL: &str = "notify-popup";
/// 后端 → 卡片窗口：全量卡片列表。
pub const NOTIFY_POPUP_CARDS_EVENT: &str = "notify-popup:cards";
/// 后端 → 主窗口：卡片窗口已销毁（主窗口停止向它推会话目录）。
pub const NOTIFY_POPUP_CLOSED_EVENT: &str = "notify-popup:closed";
/// 后端 → 主窗口：这些卡片已被关闭（主窗口把对应通知标已读）。
pub const NOTIFY_POPUP_DISMISSED_EVENT: &str = "notify-popup:dismissed";
/// 后端 → 主窗口：「完成时直接弹出终端」——请主窗口把该会话的标签弹成独立窗口。
pub const NOTIFY_POPUP_AUTO_POP_OUT_EVENT: &str = "notify-popup:auto-pop-out";

/// 队列上限：窗口里最多叠 4 张，其余折叠成「还有 N 条」；再多的旧卡直接丢弃（仍在通知历史里）。
const MAX_CARDS: usize = 20;
/// 自动弹出终端失败时回退成卡片所需的暂存上限。
const MAX_PENDING_POP_OUTS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PopupCategory {
    Completed,
    Failed,
    Waiting,
}

/// 只认确定性的 kind（与前端 notificationTaxonomy 的精确映射一致），不猜文本。
/// 会话退出（session_exited）刻意不进卡片：关标签杀 PTY 也会走这条，弹卡就是噪音。
pub fn classify_popup_category(kind: &str, requires_input: Option<bool>) -> Option<PopupCategory> {
    if requires_input == Some(true) || kind == "waiting_input" {
        return Some(PopupCategory::Waiting);
    }
    match kind {
        "turn_end" | "task_completed" => Some(PopupCategory::Completed),
        "error" | "task_failed" => Some(PopupCategory::Failed),
        _ => None,
    }
}

/// 卡片窗口渲染所需的数据。标题 / 项目名 / CLI 由卡片窗口经主窗口的会话目录补齐
/// （与侧栏、任务球同一套命名规则），这里只带后端确知的字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PopupCard {
    /// 与 `notification-sent` 的 id 相同：主窗口据此把历史里的那条标已读。
    pub id: String,
    pub session_id: String,
    pub category: PopupCategory,
    pub kind: String,
    /// 后端原始标题（会话目录没到时的兜底）。
    pub title: String,
    /// 只放真实内容（AI 摘要 / 提问 / 错误类型）；内置的占位文案不放。
    pub body: Option<String>,
    pub timestamp: u64,
    /// 本轮耗时（从进入忙碌态起算），拿不到就是 None。
    pub duration_ms: Option<u64>,
    pub input_placeholder: Option<String>,
}

/// 主窗口上报：会话在哪个窗口里当前可见（主窗口 = "main"，弹出标签 = "popup-<tabId>"）。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchEntry {
    pub session_id: String,
    pub window_label: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttentionState {
    pub main_focused: bool,
    /// 该会话所在的某个可见窗口正处于焦点。
    pub session_watched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryInput {
    pub delivery: NotificationDelivery,
    pub only_when_unfocused: bool,
    /// 这条通知能否进卡片窗口：分类命中 + 有会话 + 桌面运行时 + 未被「暂不提醒」。
    pub popup_eligible: bool,
    /// 是否按会话粒度判断「盯着」；false 时退回旧口径（主窗口是否聚焦）。
    pub session_scoped: bool,
    pub attention: AttentionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryPlan {
    pub system: bool,
    pub popup: bool,
}

/// 投递决策。返回 None = 跳过（用户正盯着，原 `skipped("window_focused")`）。
///
/// - 「盯着」：会话粒度 = 该会话可见的窗口正处于焦点；否则退回主窗口是否聚焦。
///   主窗口在前台但看的是别的标签，不算盯着（扩展后的 onlyWhenUnfocused）。
/// - 卡片窗口无论 onlyWhenUnfocused 怎么设，都不给正盯着的会话弹卡。
/// - 卡片接手了就不再发系统通知（Both 除外）；卡片没接手（不符合分类、正盯着而
///   onlyWhenUnfocused 关闭等）时系统通知照旧，不让通知凭空消失。
pub fn plan_delivery(input: DeliveryInput) -> Option<DeliveryPlan> {
    let attending = if input.session_scoped {
        input.attention.session_watched
    } else {
        input.attention.main_focused
    };
    if input.only_when_unfocused && attending {
        return None;
    }
    let popup = input.popup_eligible && input.delivery.includes_popup() && !attending;
    let system = input.delivery.includes_system() || !popup;
    Some(DeliveryPlan { system, popup })
}

/// 单轮计时：进入忙碌态时起表。从 WaitingInput / 忙碌态继续不重置（同一轮），
/// 从 Idle / Error / Exited / Initializing 进入忙碌态视为新一轮。
#[derive(Default)]
struct TurnClock {
    started: HashMap<String, Instant>,
}

impl TurnClock {
    fn on_transition(
        &mut self,
        session_id: &str,
        from_continues_turn: bool,
        to_busy: bool,
        now: Instant,
    ) {
        if !to_busy {
            return;
        }
        if from_continues_turn {
            self.started.entry(session_id.to_string()).or_insert(now);
        } else {
            self.started.insert(session_id.to_string(), now);
        }
    }

    fn elapsed(&self, session_id: &str, now: Instant) -> Option<Duration> {
        self.started
            .get(session_id)
            .map(|start| now.saturating_duration_since(*start))
    }
}

/// 卡片窗口定位用的显示器工作区（物理像素 + 缩放）。窗口存活期间固定在建窗时的那块屏，
/// 避免高度变化时跟着鼠标在屏幕间跳。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkArea {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

#[derive(Default)]
struct PopupState {
    /// 新的在前。
    cards: Vec<PopupCard>,
    watch: Vec<WatchEntry>,
    clock: TurnClock,
    /// 卡片窗口上报的内容高度（逻辑像素）；None = 还没量到。
    content_height: Option<f64>,
    work_area: Option<WorkArea>,
    /// 「完成时直接弹出终端」已请求、等主窗口回执的卡片；失败时回退成卡片。
    pending_pop_outs: Vec<PopupCard>,
    /// 静音期间没能显示的「等你回答」卡片（每个会话一张），静音结束时核对后再出一次。
    muted_waiting: Vec<PopupCard>,
}

impl PopupState {
    fn hold_muted(&mut self, card: PopupCard) {
        if card.category != PopupCategory::Waiting {
            return;
        }
        self.forget_muted(&card.session_id);
        self.muted_waiting.insert(0, card);
        self.muted_waiting.truncate(MAX_CARDS);
    }

    fn forget_muted(&mut self, session_id: &str) {
        self.muted_waiting
            .retain(|card| card.session_id != session_id);
    }
}

#[derive(Default)]
pub struct NotifyPopupService {
    state: Mutex<PopupState>,
    /// 串行化建窗 / 销毁：两条通知几乎同时到达时，第二个必须看到第一个建好的窗口。
    pub(crate) window_lock: Mutex<()>,
}

impl NotifyPopupService {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PopupState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 入队并按会话去重：同一会话的旧卡被替换掉。返回被替换掉的旧卡 id。
    pub fn upsert(&self, card: PopupCard) -> Vec<String> {
        let mut state = self.lock();
        let replaced: Vec<String> = state
            .cards
            .iter()
            .filter(|existing| existing.session_id == card.session_id)
            .map(|existing| existing.id.clone())
            .collect();
        state
            .cards
            .retain(|existing| existing.session_id != card.session_id);
        state.cards.insert(0, card);
        state.cards.truncate(MAX_CARDS);
        replaced
    }

    pub fn cards(&self) -> Vec<PopupCard> {
        self.lock().cards.clone()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().cards.is_empty()
    }

    /// 关闭一张卡；返回是否真的删掉了。
    pub fn dismiss(&self, id: &str) -> bool {
        let mut state = self.lock();
        let before = state.cards.len();
        state.cards.retain(|card| card.id != id);
        state.cards.len() != before
    }

    /// 静音时清空：挂着的卡片和等回执的「弹出终端」都不再弹。
    /// 不返回 id——它们没被看过，在通知历史里要保持未读。
    pub fn clear(&self) {
        let mut state = self.lock();
        let cards = std::mem::take(&mut state.cards);
        state.pending_pop_outs.clear();
        // 队列是新的在前，倒着放回去保持顺序
        for card in cards.into_iter().rev() {
            state.hold_muted(card);
        }
    }

    /// 静音中来了一张卡：等人回答的记下来，其余只留在通知历史里。
    pub fn hold_muted(&self, card: PopupCard) {
        self.lock().hold_muted(card);
    }

    /// 取走已经不在静音中的卡片（取走即不会再出第二次）。旧的在前。
    pub fn take_unmuted(&self, muted: impl Fn(&str) -> bool) -> Vec<PopupCard> {
        let mut state = self.lock();
        let (keep, mut ready): (Vec<_>, Vec<_>) = std::mem::take(&mut state.muted_waiting)
            .into_iter()
            .partition(|card| muted(&card.session_id));
        state.muted_waiting = keep;
        ready.reverse();
        ready
    }

    /// 收起这些会话的卡片，返回被收起的卡片 id。
    pub fn dismiss_sessions(&self, sessions: &[String]) -> Vec<String> {
        if sessions.is_empty() {
            return Vec::new();
        }
        let mut state = self.lock();
        let mut removed = Vec::new();
        state.cards.retain(|card| {
            let hit = sessions.iter().any(|sid| sid == &card.session_id);
            if hit {
                removed.push(card.id.clone());
            }
            !hit
        });
        removed
    }

    pub fn set_watch(&self, entries: Vec<WatchEntry>) {
        self.lock().watch = entries;
    }

    /// 会话当前可见于哪些窗口。
    pub fn watching_windows(&self, session_id: &str) -> Vec<String> {
        self.lock()
            .watch
            .iter()
            .filter(|entry| entry.session_id == session_id)
            .map(|entry| entry.window_label.clone())
            .collect()
    }

    /// 在某个窗口里可见、且有卡片挂着的会话。
    pub fn carded_sessions_visible_in(&self, window_label: &str) -> Vec<String> {
        let state = self.lock();
        state
            .cards
            .iter()
            .filter(|card| {
                state.watch.iter().any(|entry| {
                    entry.window_label == window_label && entry.session_id == card.session_id
                })
            })
            .map(|card| card.session_id.clone())
            .collect()
    }

    /// 有卡片挂着的全部会话（去重）。
    pub fn carded_sessions(&self) -> Vec<String> {
        let mut sessions: Vec<String> = Vec::new();
        for card in &self.lock().cards {
            if !sessions.contains(&card.session_id) {
                sessions.push(card.session_id.clone());
            }
        }
        sessions
    }

    pub fn note_transition(&self, session_id: &str, from_continues_turn: bool, to_busy: bool) {
        let mut state = self.lock();
        if to_busy && !from_continues_turn {
            // 开始了新的一轮 = 已经回答过。同一轮里继续干活不算：提问可能就是这轮中途发的。
            state.forget_muted(session_id);
        }
        state
            .clock
            .on_transition(session_id, from_continues_turn, to_busy, Instant::now());
    }

    pub fn turn_elapsed_ms(&self, session_id: &str) -> Option<u64> {
        self.lock()
            .clock
            .elapsed(session_id, Instant::now())
            .map(|d| d.as_millis() as u64)
    }

    pub fn forget_session(&self, session_id: &str) {
        let mut state = self.lock();
        state.clock.started.remove(session_id);
        state.forget_muted(session_id);
        state.watch.retain(|entry| entry.session_id != session_id);
    }

    pub fn content_height(&self) -> Option<f64> {
        self.lock().content_height
    }

    pub fn set_content_height(&self, height: f64) {
        self.lock().content_height = Some(height);
    }

    pub fn work_area(&self) -> Option<WorkArea> {
        self.lock().work_area
    }

    pub fn set_work_area(&self, area: Option<WorkArea>) {
        self.lock().work_area = area;
    }

    /// 窗口销毁后清掉与窗口绑定的状态，下次建窗重新选屏、重新量高度。
    pub fn reset_window_state(&self) {
        let mut state = self.lock();
        state.content_height = None;
        state.work_area = None;
    }

    pub fn push_pending_pop_out(&self, card: PopupCard) {
        let mut state = self.lock();
        state
            .pending_pop_outs
            .retain(|pending| pending.session_id != card.session_id);
        state.pending_pop_outs.insert(0, card);
        state.pending_pop_outs.truncate(MAX_PENDING_POP_OUTS);
    }

    pub fn take_pending_pop_out(&self, card_id: &str) -> Option<PopupCard> {
        let mut state = self.lock();
        let index = state
            .pending_pop_outs
            .iter()
            .position(|card| card.id == card_id)?;
        Some(state.pending_pop_outs.remove(index))
    }
}

#[cfg(test)]
#[path = "notify_popup_service_tests.rs"]
mod tests;
