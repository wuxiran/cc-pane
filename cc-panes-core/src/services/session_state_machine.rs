//! SessionStateMachine — hook 驱动的会话状态机
//!
//! ## 角色
//! 主进程的"会话事件总线"。所有 hook 子命令通过 POST /api/hook-event 上报 cc-pane
//! 抽象事件（CcPaneEvent），此模块依据状态转移表更新 SessionStatus，并触发通知。
//!
//! ## 与现有 terminal_service 的关系
//! - terminal_service::SessionStatus 仍是 status 主存储（每个 session 一个 Mutex<SessionStatus>）
//! - 本模块**不直接持有** session 状态，而是通过回调更新 terminal_service 中的 status Mutex
//! - terminal_service 的 PTY ANSI 推断（infer_status）作为兜底：仅在 hook 30s 静默时生效
//!   （由 last_hook_event_at 时间戳控制；具体在阶段 2.8 落地）
//!
//! ## 通知触发（§4.4）
//! 状态跃迁时调用 NotificationService::on_status_transition（阶段 2.6 落地）。
//! 阶段 2.2 先把"跃迁事件"埋好接口，通知逻辑在 2.6 接入。
//!
//! ## 阶段 2.7（长工具 60s timer）
//! 进入 ToolRunning(name) 时启动 tokio oneshot timer；离开时取消。
//! 本文件只预留 spawn_long_tool_timer 接口，timer 真实落地在 2.7。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cc_cli_adapters::{CcPaneEvent, CompactPhase, HookInfo};
use tracing::{debug, info, warn};

use crate::services::terminal_service::SessionStatus;

/// hook 事件的到达通道。
///
/// 同一个 hook 触发会经两条通道上报：HTTP POST /api/hook-event（带完整 payload）
/// 和 PTY in-band OSC 777 标记（cc-panes-cli-hook 的 terminalSequence 输出，
/// 由 osc_state_detect 解析）。本地运行时两条都通，WSL/SSH 运行时 HTTP 可能
/// 到不了后端，OSC 随终端字节流必达。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventChannel {
    Http,
    Osc,
}

/// 跨通道去重窗口：同名事件在此窗口内从**另一条**通道再次到达时视为
/// 同一次 hook 的重复投递，丢弃。窗口需远大于双通道到达的偏差（毫秒级），
/// 又远小于相邻两次真实 hook 事件的最短间隔。
const CROSS_CHANNEL_DEDUP_WINDOW_SECS: u64 = 2;

/// 事件 payload 里的标记：这个 TurnEnd / SessionInit 只是「CLI 回到空闲」的推断（agy OSC 7501 的
/// `idle`），会话已经处于 Error 时不覆盖它——HTTP hook 报了 error、随后 OSC 才报 idle。
pub const PRESERVE_ERROR_KEY: &str = "preserveError";
/// payload 标记：这一轮是被用户打断的（终端状态 working → idle，没有 done）。
pub const INTERRUPTED_KEY: &str = "interrupted";
/// 最近这么久内还有输出，就不把没有心跳的忙碌状态当成陈旧（Codex 一轮中间没有事件）。
const RECENT_OUTPUT_MS: u64 = 30_000;

/// 去重记忆条数。单槽会被重排击穿：A(Http)→B(Http)→A(Osc) 序列里
/// A 的 OSC 副本因记忆已被 B 覆盖而重复应用（如 turn_seq 多计）。
const DEDUP_MEMORY: usize = 4;

/// 单个 session 的状态机内部状态
#[derive(Debug, Clone)]
pub struct SessionStateEntry {
    pub status: SessionStatus,
    /// 当前 ToolRunning 时的工具名（仅 ToolRunning 状态有意义）
    pub current_tool_name: Option<String>,
    /// 当前 ToolRunning 的简短摘要，用于前端活动徽章展示。
    pub current_tool_summary: Option<String>,
    /// 最后一次收到 hook 事件的时间（用于 2.8 ANSI 推断降级判定）
    pub last_hook_event_at: Instant,
    /// 最近数次已应用事件（事件名 + 时间 + 通道），用于跨通道去重
    last_applied_events: Vec<(&'static str, Instant, EventChannel)>,
    /// 最近一次状态机更新的 epoch 毫秒时间戳。
    pub updated_at: u64,
    /// 当前 ToolRunning 工具的 tool_use_id（用于长工具 timer 与通知 dedupe）
    pub current_tool_use_id: Option<String>,
    /// 当前轮序号（每个 TurnEnd 自增；用于通知 dedupe_key）
    pub turn_seq: u64,
    /// 进入 Compacting 之前的状态，压缩完回到这里。
    before_compact: Option<SessionStatus>,
    /// 上一轮结束时的回复原文；新一轮开始即清空
    pub last_message: Option<String>,
    /// task_binding_id（hook 上报时附带）
    pub task_binding_id: Option<String>,
    /// At startup a queue worker registers a baseline before any fresh hook event arrives.
    /// That baseline must not be mistaken for an observed idle transition.
    automatic_submit_observed: bool,
    /// Only sessions managed by the queue worker require the PTY quiet-window guard.
    automatic_submit_pty_guard: bool,
}

impl SessionStateEntry {
    fn new() -> Self {
        Self {
            status: SessionStatus::Initializing,
            current_tool_name: None,
            current_tool_summary: None,
            last_hook_event_at: Instant::now(),
            last_applied_events: Vec::new(),
            updated_at: current_epoch_millis(),
            current_tool_use_id: None,
            turn_seq: 0,
            before_compact: None,
            last_message: None,
            task_binding_id: None,
            automatic_submit_observed: true,
            automatic_submit_pty_guard: false,
        }
    }

    fn new_automatic_submit_baseline() -> Self {
        Self {
            automatic_submit_observed: false,
            ..Self::new()
        }
    }
}

/// 一个事件里状态机用得到的内容。状态机不认识任何一家 CLI 的字段名：hook 载荷先由 adapter 的
/// `decode_hook` 归一成 [`HookInfo`]，再转成它。
#[derive(Debug, Clone, Default)]
pub struct EventDetail {
    pub tool_name: Option<String>,
    pub tool_use_id: Option<String>,
    pub tool_summary: Option<String>,
    pub error_type: Option<String>,
    pub compact: Option<CompactPhase>,
    preserve_error: bool,
    interrupted: bool,
}

impl From<&HookInfo> for EventDetail {
    fn from(info: &HookInfo) -> Self {
        Self {
            tool_name: info.tool_name.clone(),
            tool_use_id: info.tool_use_id.clone(),
            tool_summary: info.tool_summary.clone(),
            error_type: info.error_type.clone(),
            compact: info.compact,
            ..Self::default()
        }
    }
}

/// CC-Panes 自己造的事件（OSC 通道、测试）用的标准字段，不要拿 CLI 的原始载荷走这里。
impl From<&serde_json::Value> for EventDetail {
    fn from(value: &serde_json::Value) -> Self {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let flag = |key: &str| value.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        Self {
            tool_name: text("tool_name"),
            tool_use_id: text("tool_use_id"),
            tool_summary: text("tool_summary"),
            error_type: text("error_type"),
            compact: None,
            preserve_error: flag(PRESERVE_ERROR_KEY),
            interrupted: flag(INTERRUPTED_KEY),
        }
    }
}

/// 一次状态跃迁记录（送给 NotificationService 等订阅方）
#[derive(Debug, Clone)]
pub struct StateTransition {
    pub pty_session_id: String,
    pub from: SessionStatus,
    pub to: SessionStatus,
    pub turn_seq: u64,
    pub tool_use_id: Option<String>,
    /// 进入 ToolRunning 时的工具名（其他状态为 None）
    pub tool_name: Option<String>,
    pub task_binding_id: Option<String>,
    /// 触发本次跃迁的 cc-pane 事件（仅供调试/通知文案）
    pub trigger_event: String,
    /// 原始 hook payload 中的可选错误类型（仅 Error 跃迁时填充）
    pub error_type: Option<String>,
    /// TurnEnd 时这一轮最后的回复原文（见 [`SessionStateMachine::note_last_reply`]）
    pub last_message: Option<String>,
    /// 回到 Idle 但不发「完成」通知：这一轮被用户打断（[`INTERRUPTED_KEY`]），或只是压缩完上下文。
    pub interrupted: bool,
}

/// 订阅状态跃迁的回调（阶段 2.6 NotificationService 实现）
pub type TransitionListener = Arc<dyn Fn(&StateTransition) + Send + Sync>;

/// SessionStateMachine —— 整个进程一个实例。
///
/// 内部用 Mutex<HashMap> 保存所有 session 的状态机条目。读写都加锁，但都是 O(1)。
pub struct SessionStateMachine {
    entries: Mutex<HashMap<String, SessionStateEntry>>,
    listeners: Mutex<Vec<TransitionListener>>,
    transition_tx: tokio::sync::broadcast::Sender<StateTransition>,
}

impl SessionStateMachine {
    pub fn new() -> Self {
        let (transition_tx, _) = tokio::sync::broadcast::channel(256);
        Self {
            entries: Mutex::new(HashMap::new()),
            listeners: Mutex::new(Vec::new()),
            transition_tx,
        }
    }

    /// 记下这一轮最后的回复，随后的 TurnEnd 跃迁会带上它。原文由 adapter 从 hook 载荷读出
    /// （`CliToolAdapter::decode_hook`），状态机不认识各 CLI 的字段名。
    pub fn note_last_reply(&self, pty_session_id: &str, reply: String) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .entry(pty_session_id.to_string())
            .or_insert_with(SessionStateEntry::new)
            .last_message = Some(reply);
    }

    /// 订阅状态跃迁。阶段 2.6 NotificationService 会注册一个回调进来。
    pub fn subscribe(&self, listener: TransitionListener) {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push(listener);
        }
    }

    /// 订阅真实状态跃迁。接收方落后时应重查当前状态，而不是依赖逐条回放。
    pub fn subscribe_transitions(&self) -> tokio::sync::broadcast::Receiver<StateTransition> {
        self.transition_tx.subscribe()
    }

    /// Establishes a post-startup observation baseline for an automatically managed queue.
    /// Registration alone never authorizes a submit; a fresh hook event or the dual-stale
    /// fallback must be observed first.
    pub fn register_for_automatic_submit(&self, pty_session_id: &str) -> Instant {
        let mut entries = match self.entries.lock() {
            Ok(entries) => entries,
            Err(error) => error.into_inner(),
        };
        entries
            .entry(pty_session_id.to_string())
            .or_insert_with(SessionStateEntry::new_automatic_submit_baseline);
        let entry = entries
            .get_mut(pty_session_id)
            .expect("automatic submit entry was just inserted");
        entry.automatic_submit_pty_guard = true;
        entry.last_hook_event_at
    }

    /// Consumes the idle observation used for an automatic submit.
    /// A later dispatch must wait for a fresh hook event or the dual-stale fallback.
    pub fn mark_automatic_submit_started(&self, pty_session_id: &str) {
        let mut entries = match self.entries.lock() {
            Ok(entries) => entries,
            Err(error) => error.into_inner(),
        };
        let entry = entries
            .entry(pty_session_id.to_string())
            .or_insert_with(SessionStateEntry::new_automatic_submit_baseline);
        entry.automatic_submit_observed = false;
        entry.last_hook_event_at = Instant::now();
        entry.updated_at = current_epoch_millis();
    }

    /// 处理一个 hook 事件（HTTP 通道，保持原签名兼容）。
    ///
    /// 返回 (from, to)，用于 HTTP handler 把跃迁回执给 hook（hook 可选择忽略）。
    pub fn on_event(
        &self,
        pty_session_id: &str,
        event: &CcPaneEvent,
        task_binding_id: Option<String>,
        detail: impl Into<EventDetail>,
    ) -> (SessionStatus, SessionStatus) {
        self.on_event_with_channel(
            pty_session_id,
            event,
            task_binding_id,
            detail,
            EventChannel::Http,
        )
    }

    /// 处理一个 hook 事件，标注到达通道。
    ///
    /// 跨通道去重：同名事件在 2s 窗口内从另一条通道重复到达时丢弃
    /// （返回 (current, current)，不产生跃迁）。同通道的快速重复
    /// （如连续两次 tool-before）是真实事件，照常应用。
    pub fn on_event_with_channel(
        &self,
        pty_session_id: &str,
        event: &CcPaneEvent,
        task_binding_id: Option<String>,
        detail: impl Into<EventDetail>,
        channel: EventChannel,
    ) -> (SessionStatus, SessionStatus) {
        self.process_event(
            pty_session_id,
            event,
            task_binding_id,
            detail,
            channel,
            false,
        )
    }

    /// Update desktop queue and IM subscribers without re-running host-side
    /// terminal writes, report delivery or workbench effects.
    pub fn on_mirrored_event(
        &self,
        pty_session_id: &str,
        event: &CcPaneEvent,
        task_binding_id: Option<String>,
        detail: impl Into<EventDetail>,
    ) -> (SessionStatus, SessionStatus) {
        self.process_event(
            pty_session_id,
            event,
            task_binding_id,
            detail,
            EventChannel::Http,
            true,
        )
    }

    fn process_event(
        &self,
        pty_session_id: &str,
        event: &CcPaneEvent,
        task_binding_id: Option<String>,
        detail: impl Into<EventDetail>,
        channel: EventChannel,
        mirror: bool,
    ) -> (SessionStatus, SessionStatus) {
        let detail = detail.into();
        let mut entries = match self.entries.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        let entry = entries
            .entry(pty_session_id.to_string())
            .or_insert_with(SessionStateEntry::new);
        let from = entry.status;

        let event_name = cc_pane_event_name(event);
        let is_cross_channel_dup = entry.last_applied_events.iter().any(|(name, at, ch)| {
            *name == event_name
                && *ch != channel
                && at.elapsed().as_secs() < CROSS_CHANNEL_DEDUP_WINDOW_SECS
        });
        if is_cross_channel_dup {
            debug!(
                pty_session_id = pty_session_id,
                event = event_name,
                channel = ?channel,
                "cross-channel duplicate hook event dropped"
            );
            return (from, from);
        }
        entry.automatic_submit_observed = true;
        if entry.last_applied_events.len() >= DEDUP_MEMORY {
            entry.last_applied_events.remove(0);
        }
        entry
            .last_applied_events
            .push((event_name, Instant::now(), channel));

        if let Some(id) = task_binding_id.clone() {
            entry.task_binding_id = Some(id);
        }
        entry.last_hook_event_at = Instant::now();
        entry.updated_at = current_epoch_millis();

        // agy OSC 7501 的 idle（[`PRESERVE_ERROR_KEY`]）：已经是 Error 时不洗掉、不加 turn。
        let preserve_error = matches!(from, SessionStatus::Error)
            && matches!(event, CcPaneEvent::TurnEnd | CcPaneEvent::SessionInit)
            && detail.preserve_error;

        // 状态转移表（§4.2）
        let (next, tool_use_id_change, tool_name_change) = match event {
            _ if preserve_error => (from, None, None),
            // 压缩完接着之前的状态：本来空闲就回到空闲。压缩开始那条可能没到或晚到，
            // 这时状态没变过，保持原样。
            CcPaneEvent::SessionResume if detail.compact == Some(CompactPhase::Finished) => {
                let before = entry.before_compact.take();
                let next = match from {
                    SessionStatus::Compacting => before.unwrap_or(SessionStatus::Idle),
                    other => other,
                };
                (next, None, None)
            }
            CcPaneEvent::SessionInit | CcPaneEvent::SessionResume => {
                (SessionStatus::Initializing, None, None)
            }
            CcPaneEvent::PromptBefore => (SessionStatus::Thinking, None, None),
            CcPaneEvent::ToolBefore(_) => {
                let tool_name = detail.tool_name.unwrap_or_else(|| "tool".into());
                let tool_use_id = detail.tool_use_id;
                entry.current_tool_use_id = tool_use_id.clone();
                entry.current_tool_name = Some(tool_name.clone());
                entry.current_tool_summary = detail.tool_summary;
                (SessionStatus::ToolRunning, tool_use_id, Some(tool_name))
            }
            CcPaneEvent::ToolAfter(_) => {
                // 工具结束 → 回到 Thinking（如果之前是 ToolRunning），否则保持不变
                let was_tool_use_id = entry.current_tool_use_id.take();
                entry.current_tool_name = None;
                entry.current_tool_summary = None;
                if matches!(from, SessionStatus::ToolRunning) {
                    (SessionStatus::Thinking, was_tool_use_id, None)
                } else {
                    (from, was_tool_use_id, None)
                }
            }
            CcPaneEvent::TurnEnd => {
                entry.turn_seq += 1;
                entry.current_tool_name = None;
                entry.current_tool_summary = None;
                (SessionStatus::Idle, None, None)
            }
            // 没在干活时的自动压缩（Claude 的 idleCompaction）是后台整理，之后也没有任何事件
            // 来收尾：标成忙碌就会一直停在那里。只有用户自己敲的压缩命令才显示。
            CcPaneEvent::BeforeCompact
                if !from.is_busy() && detail.compact != Some(CompactPhase::ManualStart) =>
            {
                (from, None, None)
            }
            CcPaneEvent::BeforeCompact => {
                if from != SessionStatus::Compacting {
                    // 工具状态不留：压缩发生在两次请求之间，工具已经跑完
                    entry.before_compact = Some(match from {
                        busy if busy.is_busy() => SessionStatus::Thinking,
                        other => other,
                    });
                }
                entry.current_tool_name = None;
                entry.current_tool_summary = None;
                (SessionStatus::Compacting, None, None)
            }
            CcPaneEvent::WaitingInput => {
                let tool_use_id = detail.tool_use_id;
                entry.current_tool_name = None;
                entry.current_tool_summary = None;
                (SessionStatus::WaitingInput, tool_use_id, None)
            }
            CcPaneEvent::Error => {
                entry.current_tool_name = None;
                entry.current_tool_summary = None;
                (SessionStatus::Error, None, None)
            }
            CcPaneEvent::SessionEnd => {
                entry.current_tool_name = None;
                entry.current_tool_summary = None;
                (SessionStatus::Exited, None, None)
            }
        };

        entry.status = next;
        let turn_seq = entry.turn_seq;
        let task_binding_id_snapshot = entry.task_binding_id.clone();
        let trigger_event = cc_pane_event_name(event).to_string();
        let error_type = if matches!(event, CcPaneEvent::Error) {
            detail.error_type
        } else {
            None
        };
        // SessionEnd 也清：shell 标签里 agent 退出后的 OSC 133;D 会再报一次 TurnEnd。
        if matches!(event, CcPaneEvent::PromptBefore | CcPaneEvent::SessionEnd) {
            entry.last_message = None;
        }
        let last_message = if matches!(event, CcPaneEvent::TurnEnd) {
            entry.last_message.clone()
        } else {
            None
        };
        drop(entries);

        let transition = StateTransition {
            pty_session_id: pty_session_id.to_string(),
            from,
            to: next,
            turn_seq,
            tool_use_id: tool_use_id_change,
            tool_name: tool_name_change,
            task_binding_id: task_binding_id_snapshot,
            trigger_event,
            error_type,
            last_message,
            // 压缩完回到空闲不是「任务完成」
            interrupted: detail.interrupted || detail.compact == Some(CompactPhase::Finished),
        };

        // status 变化时广播；ToolBefore 即使仍是 ToolRunning 也广播，
        // 这样连续工具调用会重新启动长工具 timer。
        // 压缩完落在空闲也广播：压缩期间的连续输出会解除终端侧的空闲保护，
        // 这一条让它重新落回空闲，否则屏幕推断出的忙碌没人清。
        let compacted_to_idle =
            detail.compact == Some(CompactPhase::Finished) && transition.to == SessionStatus::Idle;
        let should_notify = transition.from != transition.to
            || matches!(event, CcPaneEvent::ToolBefore(_))
            || compacted_to_idle;
        if should_notify {
            debug!(
                pty_session_id = pty_session_id,
                from = ?transition.from,
                to = ?transition.to,
                event = %transition.trigger_event,
                "session state transition"
            );
            if mirror {
                let _ = self.transition_tx.send(transition);
            } else {
                self.notify_listeners(&transition);
            }
        } else {
            debug!(
                pty_session_id = pty_session_id,
                event = %transition.trigger_event,
                "hook event arrived but status unchanged"
            );
        }

        (from, next)
    }

    /// 由 terminal_service 在 PTY 退出时调用，强制进入 Exited（即使 SessionEnd hook 未来过）。
    pub fn force_exited(&self, pty_session_id: &str) {
        let mut entries = match self.entries.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        let Some(entry) = entries.get_mut(pty_session_id) else {
            return;
        };
        let from = entry.status;
        if matches!(from, SessionStatus::Exited) {
            return;
        }
        entry.status = SessionStatus::Exited;
        entry.current_tool_name = None;
        entry.current_tool_summary = None;
        entry.current_tool_use_id = None;
        entry.updated_at = current_epoch_millis();
        let task_binding_id = entry.task_binding_id.clone();
        let turn_seq = entry.turn_seq;
        drop(entries);
        let transition = StateTransition {
            pty_session_id: pty_session_id.to_string(),
            from,
            to: SessionStatus::Exited,
            turn_seq,
            tool_use_id: None,
            tool_name: None,
            task_binding_id,
            trigger_event: "pty-exit".into(),
            error_type: None,
            last_message: None,
            interrupted: false,
        };
        info!(
            pty_session_id = pty_session_id,
            "PTY exit forced state machine into Exited"
        );
        self.notify_listeners(&transition);
    }

    /// 查询当前状态（无锁失败时返回 None）。
    pub fn snapshot(&self, pty_session_id: &str) -> Option<SessionStateEntry> {
        self.entries.lock().ok()?.get(pty_session_id).cloned()
    }

    /// 返回面向 UI/stats 展示的有效状态。陈旧 busy 只在查询结果中回落为 Idle，
    /// 状态机条目和 TerminalSession.status 均保持原值，后续新事件仍可正常接续。
    pub fn status_for_query(
        &self,
        pty_session_id: &str,
        stored_status: SessionStatus,
        last_output_at: u64,
    ) -> SessionStatus {
        if current_epoch_millis().saturating_sub(last_output_at) < RECENT_OUTPUT_MS {
            return stored_status;
        }
        self.status_for_query_at(pty_session_id, stored_status, Instant::now())
    }

    #[doc(hidden)]
    pub fn status_for_query_at(
        &self,
        pty_session_id: &str,
        stored_status: SessionStatus,
        now: Instant,
    ) -> SessionStatus {
        if !stored_status.is_busy() {
            return stored_status;
        }
        let entries = match self.entries.lock() {
            Ok(entries) => entries,
            Err(error) => error.into_inner(),
        };
        let Some(entry) = entries.get(pty_session_id) else {
            return stored_status;
        };
        // hook 说空闲，忙碌只是从屏幕文字猜出来的（空闲时自动压缩的转圈、重绘出的旧文本），
        // 之后不会再有任何 hook 来收尾。走到这里终端已经安静了一阵：信 hook。
        if entry.status == SessionStatus::Idle {
            return SessionStatus::Idle;
        }
        if !entry.status.is_busy() {
            return stored_status;
        }
        let stale_for = now.saturating_duration_since(entry.last_hook_event_at);
        if stale_for.as_secs() > crate::constants::session_state::STALE_BUSY_TIMEOUT_SECS {
            SessionStatus::Idle
        } else {
            stored_status
        }
    }

    /// 返回允许自动向终端提交文本的严格状态。
    ///
    /// UI 可以在 hook 陈旧后降级显示 Idle；自动提交还必须确认 PTY 输出同样陈旧。
    /// 显式的 TurnEnd/WaitingInput 跃迁不需要等待陈旧阈值。
    pub fn status_for_automatic_submit(
        &self,
        pty_session_id: &str,
        backend_status: SessionStatus,
        last_output_at: u64,
    ) -> SessionStatus {
        let stale_output_ms = crate::constants::session_state::AUTOMATIC_SUBMIT_PTY_IDLE_MS;
        let pty_output_stale =
            current_epoch_millis().saturating_sub(last_output_at) > stale_output_ms;
        self.status_for_automatic_submit_at(
            pty_session_id,
            backend_status,
            pty_output_stale,
            Instant::now(),
        )
    }

    #[doc(hidden)]
    pub fn status_for_automatic_submit_at(
        &self,
        pty_session_id: &str,
        backend_status: SessionStatus,
        pty_output_stale: bool,
        now: Instant,
    ) -> SessionStatus {
        if matches!(backend_status, SessionStatus::Exited | SessionStatus::Error) {
            return backend_status;
        }
        let entries = match self.entries.lock() {
            Ok(entries) => entries,
            Err(error) => error.into_inner(),
        };
        let Some(entry) = entries.get(pty_session_id) else {
            return SessionStatus::Initializing;
        };

        if !entry.automatic_submit_observed {
            let baseline_stale = now
                .saturating_duration_since(entry.last_hook_event_at)
                .as_millis()
                >= crate::constants::session_state::AUTOMATIC_SUBMIT_FALLBACK_IDLE_MS as u128;
            return if matches!(backend_status, SessionStatus::Idle)
                && baseline_stale
                && pty_output_stale
            {
                SessionStatus::Idle
            } else {
                SessionStatus::Initializing
            };
        }

        match entry.status {
            SessionStatus::Idle if !entry.automatic_submit_pty_guard || pty_output_stale => {
                SessionStatus::Idle
            }
            SessionStatus::Idle => SessionStatus::Initializing,
            SessionStatus::WaitingInput => SessionStatus::WaitingInput,
            status if status.is_busy() => {
                let hook_stale = now
                    .saturating_duration_since(entry.last_hook_event_at)
                    .as_millis()
                    >= crate::constants::session_state::AUTOMATIC_SUBMIT_FALLBACK_IDLE_MS as u128;
                if hook_stale && pty_output_stale {
                    SessionStatus::Idle
                } else {
                    status
                }
            }
            status => status,
        }
    }

    /// 查询自上次 hook 事件以来已过去多少秒（供 2.8 ANSI 推断降级判定）。
    /// 没有任何 hook 事件记录时返回 None（ANSI 推断可以照常运行）。
    pub fn seconds_since_last_hook(&self, pty_session_id: &str) -> Option<u64> {
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(pty_session_id)?;
        Some(entry.last_hook_event_at.elapsed().as_secs())
    }

    fn notify_listeners(&self, transition: &StateTransition) {
        let listeners = match self.listeners.lock() {
            Ok(g) => g.clone(),
            Err(_) => {
                warn!("SessionStateMachine listeners lock poisoned");
                return;
            }
        };
        for listener in listeners.iter() {
            // 单个 listener panic 不应影响其他 listener；用 catch_unwind 兜底
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listener(transition);
            }));
        }
        // listener 先写回 TerminalSession.status，再唤醒异步等待方，避免读到旧快照。
        let _ = self.transition_tx.send(transition.clone());
    }
}

impl Default for SessionStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

// ============ payload helpers ============
//
// hook stdin JSON 字段不固定，状态机只挑感兴趣的几个；缺失时返回 None。

fn current_epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 事件名 → CcPaneEvent（`cc_pane_event_name` 的逆映射）。
/// OSC 通道只携带事件名，工具事件的 matcher 在运行期分发无意义，统一 any()。
pub fn parse_cc_pane_event_name(name: &str) -> Option<CcPaneEvent> {
    use cc_cli_adapters::ToolMatcher;
    Some(match name {
        "session-init" => CcPaneEvent::SessionInit,
        "session-resume" => CcPaneEvent::SessionResume,
        "session-end" => CcPaneEvent::SessionEnd,
        "prompt-before" => CcPaneEvent::PromptBefore,
        "tool-before" => CcPaneEvent::ToolBefore(ToolMatcher::any()),
        "tool-after" => CcPaneEvent::ToolAfter(ToolMatcher::any()),
        "turn-end" => CcPaneEvent::TurnEnd,
        "before-compact" => CcPaneEvent::BeforeCompact,
        "waiting-input" => CcPaneEvent::WaitingInput,
        "error" => CcPaneEvent::Error,
        _ => return None,
    })
}

fn cc_pane_event_name(event: &CcPaneEvent) -> &'static str {
    match event {
        CcPaneEvent::SessionInit => "session-init",
        CcPaneEvent::SessionResume => "session-resume",
        CcPaneEvent::SessionEnd => "session-end",
        CcPaneEvent::PromptBefore => "prompt-before",
        CcPaneEvent::ToolBefore(_) => "tool-before",
        CcPaneEvent::ToolAfter(_) => "tool-after",
        CcPaneEvent::TurnEnd => "turn-end",
        CcPaneEvent::BeforeCompact => "before-compact",
        CcPaneEvent::WaitingInput => "waiting-input",
        CcPaneEvent::Error => "error",
    }
}

#[cfg(test)]
#[path = "session_state_machine_tests.rs"]
mod tests;

#[test]
fn mirrored_hook_wakes_queue_subscribers_without_replaying_host_listeners() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let machine = SessionStateMachine::new();
    let mut receiver = machine.subscribe_transitions();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    machine.subscribe(Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    machine.on_mirrored_event(
        "s",
        &CcPaneEvent::PromptBefore,
        Some("b".into()),
        &serde_json::json!({}),
    );
    assert_eq!(receiver.try_recv().unwrap().to, SessionStatus::Thinking);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    machine.on_event("s", &CcPaneEvent::TurnEnd, None, &serde_json::json!({}));
    assert_eq!(receiver.try_recv().unwrap().to, SessionStatus::Idle);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
