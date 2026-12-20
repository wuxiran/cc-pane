//! 会话状态：对外类型、PTY 兜底判定与 hook 状态的合并规则。

use super::*;

/// 终端状态
///
/// **阶段 2 扩充**：从原 4 状态扩到 8 状态，承载 hook 驱动的细粒度生命周期。
/// 注意：所有变体均为单元变体，序列化为 camelCase 字符串（`"thinking"` / `"toolRunning"` ...），
/// 保持与前端 IPC 协议兼容（前端 `TerminalStatusType` 是字符串字面量并集）。
///
/// **工具名不放在枚举里**：序列化为对象会破坏前端协议。工具名由 `SessionStateMachine`
/// 单独维护在 `SessionStateEntry::current_tool_name`，前端通过 SessionStatusInfo 的扩展字段
/// （如果需要）单独获取。
// 序列化恒为 camelCase；反序列化额外用 alias 容忍 PascalCase——MCP 侧
// `waitFor` 参数的 schema 是 `Vec<String>`（枚举取值不进 schema），客户端只能
// 从工具描述猜大小写，实测两个不同的 agent（Claude 与 dsh）第一次都猜成了
// `"Idle"` 并吃了 unknown variant。alias 只影响输入端，输出照旧 camelCase。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionStatus {
    /// 启动中（hook 还没上报第一个事件）
    #[serde(alias = "Initializing")]
    Initializing,
    /// 真·空闲（TurnEnd hook 上报；或 PTY 输出超时的兜底降级）
    #[serde(alias = "Idle")]
    Idle,
    /// 思考中（PromptBefore 后、ToolBefore 前 / Stop 前）
    #[serde(alias = "Thinking")]
    Thinking,
    /// 工具调用中（ToolBefore 上报；工具名见 SessionStateEntry）
    #[serde(alias = "ToolRunning")]
    ToolRunning,
    /// 上下文压缩中（BeforeCompact 上报）
    #[serde(alias = "Compacting")]
    Compacting,
    /// 等待用户输入（Notification permission_prompt / elicitation_*）
    #[serde(alias = "WaitingInput")]
    WaitingInput,
    /// 出错（StopFailure 上报；error_type 由通知层附带）
    #[serde(alias = "Error")]
    Error,
    /// 会话退出
    #[serde(alias = "Exited")]
    Exited,
    /// **已弃用**：留作 PTY ANSI 推断的退化值，新代码应使用具体细分状态
    #[serde(rename = "active", alias = "Active")]
    Active,
}

impl SessionStatus {
    /// 是否处于"正在干活"语义（前端显示绿色家族 / 脉动动效）
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            SessionStatus::Thinking
                | SessionStatus::ToolRunning
                | SessionStatus::Compacting
                | SessionStatus::Active
        )
    }

    /// 是否终止
    pub fn is_terminal(&self) -> bool {
        matches!(self, SessionStatus::Exited)
    }
}

/// kill 的发起来源，随 `session-killed` 事件广播给所有前端。
/// 前端据此分流：user-close/mcp 关标签；orphan-reclaim/daemon-reaper 保留标签
/// 显示进程退出（回收类 kill 可能来自其他实例，静默关标签会造成"面板凭空消失"）。
/// `docs/17-provider-hot-switch.md` 预留的 ProviderSwitch 落地时在此加变体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KillReason {
    UserClose,
    Mcp,
    OrphanReclaim,
    DaemonReaper,
    LaunchTimeout,
    /// 「重启并续接」：kill 后原位重开，前端保留标签。
    Relaunch,
    #[serde(other)]
    Unknown,
}

impl KillReason {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("user-close") => KillReason::UserClose,
            Some("mcp") => KillReason::Mcp,
            Some("orphan-reclaim") => KillReason::OrphanReclaim,
            Some("daemon-reaper") => KillReason::DaemonReaper,
            Some("launch-timeout") => KillReason::LaunchTimeout,
            Some("relaunch") => KillReason::Relaunch,
            _ => KillReason::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            KillReason::UserClose => "user-close",
            KillReason::Mcp => "mcp",
            KillReason::OrphanReclaim => "orphan-reclaim",
            KillReason::DaemonReaper => "daemon-reaper",
            KillReason::LaunchTimeout => "launch-timeout",
            KillReason::Relaunch => "relaunch",
            KillReason::Unknown => "unknown",
        }
    }
}

/// 当前 `status` 是谁报的、有多可信。消费方据此决定要不要拉人：
/// 弱判据只该改界面徽章，不该弹通知、亮「需要你」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StatusSource {
    /// CLI 自己报的：HTTP hook 或 OSC 状态信号（权威）
    Hook,
    /// 读终端画面推断，强判据（审批文案、`[Y/n]`、明确的忙碌动画等）
    Pty,
    /// 读终端画面推断的「等输入」，弱判据（`?` 结尾、裸 `>`、shell 提示符）。
    /// 刚 resume 回放的回复、TUI 底栏都会命中，不能当成在等人。
    PtyWeak,
    /// 忙碌太久没有新信号，查询侧兜底降成空闲
    Decay,
    /// 进程层面的事实（已退出）
    Process,
}

/// 会话 → 当前状态来源。PTY 读线程 / hook 回写处写入，会话结束清除。
pub(crate) type StatusSourceStore = Arc<parking_lot::RwLock<HashMap<String, StatusSource>>>;

/// 记下状态来源。
pub(crate) fn note_status_source(
    store: &StatusSourceStore,
    session_id: &str,
    source: StatusSource,
) {
    store.write().insert(session_id.to_string(), source);
}

/// 终端会话状态信息
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatusInfo {
    pub session_id: String,
    pub status: SessionStatus,
    /// `status` 的来源（见 [`StatusSource`]）。`None` = 还没有任何信号 / 旧 daemon。
    /// 参与 `same_status_payload` 与前端事件去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_source: Option<StatusSource>,
    pub last_output_at: u64, // 毫秒时间戳
    pub pid: Option<u32>,    // PTY 根进程 PID
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tool_use_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_tool_summary: Option<String>,
    pub updated_at: u64,
    /// OSC 9;4（ConEmu 进度协议）兜底徽章。**独立于 `status`**：`status` 是 hook
    /// 权威的会话状态机跃迁，本字段只驱动标签/侧栏的进度动画，绝不参与状态机
    /// （F5.1）。两者并存时以 `status` 为准、徽章只叠加视觉，不打架（F5.2）。
    /// `None` = 当前无 OSC 进度信号（已清除或 TTL 衰减）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc_progress: Option<OscProgressBadge>,
    /// 会话资源策略的下发结果（0.12.22，docs/45：降级必须可见）。
    /// `None` = 不涉及（SSH）/ 未知 / 对端是 0.12.21 的 daemon。
    /// **新增 `SessionStatusInfo` 字段必须同时加进两处去重**：
    /// `terminal_daemon_event_bridge.rs::same_status_payload` 与
    /// `useTerminalStatusStore.ts` 的事件去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_policy: Option<ResourcePolicyStatus>,
    /// Job 内存通知水位越线（W5）。`None` = 未越线 / 已回落 / 未设水位 / 旧 daemon。
    /// 同样参与两处去重。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_memory_warning: Option<JobMemoryWarning>,
    /// 运行时种类（`local` / `wsl` / `ssh`），资源管理器据此认出 WSL 根去读 cgroup。
    /// `None` = 旧 daemon / 已退出会话的 dead buffer。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_kind: Option<String>,
    /// WSL 会话的发行版名（W6 cgroup 读数要按发行版批量读）。非 WSL / 旧 daemon 为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsl_distro: Option<String>,
    /// 重负载门禁排队位次（0.12.22 W8）。`None` = 不在排队。
    /// 门禁本体在 app 侧（orchestrator），当前通过 Tauri 事件 `heavy-queue-changed` 直达前端；
    /// 本字段是状态契约的保留位（daemon 侧门禁 / P7 回填时用），同样受两处去重约束。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heavy_queue: Option<HeavyQueueStatus>,
}

/// 排队位次：1-based `position` / 队列总长 `total`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeavyQueueStatus {
    pub position: u32,
    pub total: u32,
}

pub(super) fn current_epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// 两条旁路存储（OSC 徽章 / 资源策略）各自一参：与 history_repo 同款豁免，
// 合成结构体只会把 8 个 clone 点改成 8 个 struct 字面量，可读性不升反降。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_session_status_info(
    session_id: String,
    status: SessionStatus,
    last_output_at: u64,
    pid: Option<u32>,
    exit_code: Option<i32>,
    state_machine: Option<&Arc<crate::services::SessionStateMachine>>,
    osc_store: Option<&parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    policy_store: Option<&parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    memory_store: Option<&parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    runtime_kind: Option<&str>,
    wsl_distro: Option<&str>,
    source_store: Option<&StatusSourceStore>,
) -> SessionStatusInfo {
    let resource_policy = policy_store.and_then(|store| store.read().get(&session_id).cloned());
    let job_memory_warning = memory_store.and_then(|store| store.read().get(&session_id).copied());
    let snapshot = state_machine.and_then(|sm| sm.snapshot(&session_id));
    let effective_status = state_machine
        .map(|sm| sm.status_for_query(&session_id, status, last_output_at))
        .unwrap_or(status);
    let stale_busy_fallback = status.is_busy() && effective_status == SessionStatus::Idle;
    let status_source = if effective_status == SessionStatus::Exited {
        Some(StatusSource::Process)
    } else if stale_busy_fallback {
        Some(StatusSource::Decay)
    } else {
        source_store.and_then(|store| store.read().get(&session_id).copied())
    };
    // F5：OSC 9;4 徽章注入（含 TTL 衰减）。独立于 effective_status，只叠加视觉。
    let osc_progress =
        osc_store.and_then(|store| resolve_osc_progress(store, &session_id, Instant::now()));
    SessionStatusInfo {
        session_id,
        status: effective_status,
        status_source,
        last_output_at,
        pid,
        exit_code,
        current_tool_name: if stale_busy_fallback {
            None
        } else {
            snapshot
                .as_ref()
                .and_then(|entry| entry.current_tool_name.clone())
        },
        current_tool_use_id: if stale_busy_fallback {
            None
        } else {
            snapshot
                .as_ref()
                .and_then(|entry| entry.current_tool_use_id.clone())
        },
        current_tool_summary: if stale_busy_fallback {
            None
        } else {
            snapshot
                .as_ref()
                .and_then(|entry| entry.current_tool_summary.clone())
        },
        updated_at: snapshot
            .as_ref()
            .map(|entry| entry.updated_at)
            .unwrap_or(last_output_at),
        osc_progress,
        resource_policy,
        job_memory_warning,
        runtime_kind: runtime_kind.map(str::to_string),
        wsl_distro: wsl_distro.map(str::to_string),
        heavy_queue: None,
    }
}

pub(super) fn should_apply_pty_status_fallback(hook_active: bool, current: SessionStatus) -> bool {
    !hook_active && !matches!(current, SessionStatus::Exited | SessionStatus::Error)
}

/// hook Idle 保护的持续输出释放阈值：连续输出（相邻 chunk 间隔 < `IDLE_OUTPUT_GAP`）
/// 累计超过该时长，视为会话确实在跑（例如 shell 标签里 agent 退出后跑起了 build），
/// 清掉 hook 时间戳回到 PTY 推断。聚焦 / resize 重绘是单次突发，远到不了这个时长。
pub(super) const IDLE_SUSTAINED_OUTPUT_RELEASE: Duration = Duration::from_secs(4);

pub(super) const IDLE_OUTPUT_GAP: Duration = Duration::from_secs(1);

/// 只看输出时间、不看文本的连续输出计时（见 `release_hook_idle_on_sustained_output`）。
#[derive(Debug, Default)]
pub(super) struct IdleOutputStreak {
    pub(super) started_at: Option<Instant>,
    pub(super) last_at: Option<Instant>,
}

impl IdleOutputStreak {
    /// 记录一个输出 chunk，返回当前这段连续输出已持续的时长。
    pub(super) fn observe(&mut self, now: Instant) -> Duration {
        let continues = self
            .last_at
            .is_some_and(|last| now.saturating_duration_since(last) < IDLE_OUTPUT_GAP);
        if !continues {
            self.started_at = Some(now);
        }
        self.last_at = Some(now);
        self.started_at
            .map_or(Duration::ZERO, |start| now.saturating_duration_since(start))
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// hook Idle 结构化保护的第二条释放规则（第一条是用户提交输入，见 `note_user_input`）：
/// Idle 且有 hook 时间戳期间，持续输出超过 `IDLE_SUSTAINED_OUTPUT_RELEASE` 即清时间戳。
/// 不看文本，只看输出节奏，避免保护无上限地压住真实运行。返回是否发生了释放。
pub(super) fn release_hook_idle_on_sustained_output(
    status: &Mutex<SessionStatus>,
    hook_updated_at: &Mutex<Option<Instant>>,
    streak: &mut IdleOutputStreak,
    now: Instant,
) -> bool {
    // 与 update_pty_status / apply_hook_status 同样的加锁顺序：先 status 后 hook。
    let current = status.lock().unwrap_or_else(|e| e.into_inner());
    let mut hook = hook_updated_at.lock().unwrap_or_else(|e| e.into_inner());
    if *current != SessionStatus::Idle || hook.is_none() {
        streak.reset();
        return false;
    }
    if streak.observe(now) < IDLE_SUSTAINED_OUTPUT_RELEASE {
        return false;
    }
    *hook = None;
    streak.reset();
    true
}

/// 查询侧把 legacy Active 降级为 Idle 的静默时长（`get_all_status` / `get_session_status`
/// 的 8s 规则）。读线程用同一口径判断会话「此刻看起来是否静止」。
pub(super) const LEGACY_ACTIVE_DECAY_SECS: u64 = 8;

/// 多久内有过用户输入，就把随后的输出算作用户触发（提交 prompt、跑命令）。
pub(super) const UNSOLICITED_INPUT_WINDOW: Duration = Duration::from_secs(30);

/// 无人触发的输出不能把静止会话推成忙碌。
///
/// 空闲的 TUI 会在没有任何用户输入时自己重绘：resize、`?1004` 焦点上报、布局切换后的
/// 窗口尺寸变化，以及 Claude 的 recap / 更新提示。Claude 空闲画面最后一行是
/// `⏵⏵ bypass permissions on …` 这类底栏，推断成 Active，查询侧 8s 后才降级——
/// 表现为任务视图里空闲会话「运行中 · 刚刚」跳进跳出。
///
/// hook 结构化 Idle（见 `update_pty_status`）只保护走完过一轮的会话；刚恢复（resume）
/// 还没跑过一轮的会话只有 SessionStart，状态机 Initializing→Initializing 不产生跃迁，
/// 不会回写 daemon，hook_updated_at 恒为 None，完全落在纯 PTY 推断上。
///
/// 规则：会话静止（非忙碌，或 legacy Active 已超过降级时长）、最近没有用户输入、
/// 输出又推断为忙碌时，保持原状态（legacy Active 落成 Idle）；连续输出超过
/// `IDLE_SUSTAINED_OUTPUT_RELEASE` 才放行——与 hook Idle 释放同口径，真在跑的
/// 无 hook 进程（shell 里跑起的 build）仍会被识别。用户输入后的输出不受影响。
pub(super) fn gate_unsolicited_busy(
    current: SessionStatus,
    inferred: SessionStatus,
    since_prev_output: Duration,
    input_recent: bool,
    streak: &mut IdleOutputStreak,
    now: Instant,
) -> SessionStatus {
    let quiescent = match current {
        SessionStatus::Active => since_prev_output.as_secs() > LEGACY_ACTIVE_DECAY_SECS,
        SessionStatus::Exited | SessionStatus::Error => false,
        other => !other.is_busy(),
    };
    if !inferred.is_busy() || input_recent || !quiescent {
        streak.reset();
        return inferred;
    }
    if streak.observe(now) >= IDLE_SUSTAINED_OUTPUT_RELEASE {
        streak.reset();
        return inferred;
    }
    if current == SessionStatus::Active {
        SessionStatus::Idle
    } else {
        current
    }
}

pub(super) fn update_pty_status(
    status: &Mutex<SessionStatus>,
    hook_updated_at: &Mutex<Option<Instant>>,
    hook_active: bool,
    inferred: SessionStatus,
    now: Instant,
) -> (SessionStatus, bool) {
    // Match apply_hook_status's lock order so a concurrent hook cannot be
    // overwritten after this reader checked an obsolete freshness timestamp.
    let mut current = status.lock().unwrap_or_else(|e| e.into_inner());
    let last_remote_hook = *hook_updated_at.lock().unwrap_or_else(|e| e.into_inner());
    // Permission dialogs have no periodic hook heartbeat. A structured wait remains
    // authoritative until the next hook or explicit input; spinner output is not a reply.
    let structured_wait = *current == SessionStatus::WaitingInput && last_remote_hook.is_some();
    // hook 上报的 Idle 同样是结构化状态：空闲会话没有心跳，聚焦（`?1004` 焦点上报）、
    // resize 等都会让 TUI 重绘一帧，最后一行是输入框边框就被推成 Active，表现为
    // 「点一下空闲面板就变运行中」。离开 Idle 只能靠下一个 hook（PromptBefore 等），
    // 或两条释放规则：用户输入含回车（`note_user_input`），或持续输出超过约 4 秒
    // （`release_hook_idle_on_sustained_output`）——两者都清掉 hook 时间戳恢复 PTY 推断。
    // 强等待推断（审批文案 / `[Y/n]`）也不放行：有 hook 的 CLI 审批走 Notification hook，
    // 回合已结束的 Idle 画面里能匹配到的只会是历史文本被重绘。
    // HTTP（apply_hook_status）与 OSC（状态机 listener / daemon fallback）两路都会写
    // hook_updated_at，没有 hook 的 CLI 它恒为 None，纯 PTY 推断行为不变。
    let structured_idle = *current == SessionStatus::Idle && last_remote_hook.is_some();
    let recent_remote_hook = last_remote_hook
        .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(30));
    let hook_active = hook_active || recent_remote_hook || structured_wait || structured_idle;
    if should_apply_pty_status_fallback(hook_active, *current) {
        *current = inferred;
    }
    (*current, hook_active)
}

// A daemon has no orchestrator-owned state machine. OSC must still reach its
// status store; keep this fallback local so forwarded HTTP status remains authoritative.
pub(super) fn osc_fallback_state_machine(
    status: Arc<Mutex<SessionStatus>>,
    hook_updated_at: Arc<Mutex<Option<Instant>>>,
    notifier: Arc<dyn SessionNotifier>,
    reports_turns: bool,
) -> Arc<crate::services::SessionStateMachine> {
    let machine = Arc::new(crate::services::SessionStateMachine::new());
    machine.subscribe(Arc::new(move |transition| {
        let mut current = status.lock().unwrap_or_else(|e| e.into_inner());
        *current = transition.to;
        *hook_updated_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        drop(current);
        if transition.to == SessionStatus::WaitingInput && transition.from != transition.to {
            notifier.notify_waiting_input(&transition.pty_session_id);
        }
        let signal = match transition.to {
            SessionStatus::Thinking => Some(TurnSignal::Started),
            SessionStatus::Idle if transition.interrupted => Some(TurnSignal::Interrupted),
            SessionStatus::Idle => Some(TurnSignal::Ended),
            _ => None,
        };
        if let (true, Some(signal)) = (reports_turns, signal) {
            notifier.notify_turn_signal(&transition.pty_session_id, signal);
        }
    }));
    machine
}

/// OSC 状态信号 → 状态机事件（PTY 读线程回调）。
///
/// 状态更新与前端广播由 orchestrator 注册在状态机上的 listener 完成，
/// 这里只负责映射并投递；OSC 通道不携带 task_binding_id（HTTP 通道会补）。
pub(super) fn apply_osc_signal(
    sm: &Arc<crate::services::SessionStateMachine>,
    session_id: &str,
    signal: osc_state_detect::OscSignal,
) {
    use crate::services::session_state_machine::{parse_cc_pane_event_name, EventChannel};
    use cc_cli_adapters::CcPaneEvent;
    use osc_state_detect::OscSignal;

    let (event, payload) = match signal {
        OscSignal::Started { agent } => (
            CcPaneEvent::SessionInit,
            serde_json::json!({"agent": agent, "source": "osc"}),
        ),
        OscSignal::Event { name } => {
            let Some(event) = parse_cc_pane_event_name(&name) else {
                debug!(
                    session_id,
                    event = %name,
                    "unknown cc-pane event name in OSC marker, dropped"
                );
                return;
            };
            (event, serde_json::json!({"source": "osc"}))
        }
        // 133;D 只发生在 shell 标签页（launch_task 直启的 CLI 没有 shell）：
        // agent 命令结束但 shell 还活着，映射 SessionEnd 会把活会话标成
        // Exited 并触发退出通知（审阅发现）。按退出码映射为 Idle / Error。
        OscSignal::CommandExited { exit_code } => match exit_code {
            Some(code) if code != 0 => (
                CcPaneEvent::Error,
                serde_json::json!({
                    "error_type": "agent-exit",
                    "exit_code": code,
                    "source": "osc"
                }),
            ),
            _ => (
                CcPaneEvent::TurnEnd,
                serde_json::json!({"exit_code": exit_code, "source": "osc"}),
            ),
        },
        // agy 7501 idle：真进过 working 的一轮 → TurnEnd；只是启动确认框结束 → SessionInit
        // （回到「启动中」，不加 turn、不发「完成」）。两者都不洗掉已有的 Error。
        OscSignal::AgyIdle { turn_ended } => (
            if turn_ended {
                CcPaneEvent::TurnEnd
            } else {
                CcPaneEvent::SessionInit
            },
            serde_json::json!({
                "source": "osc",
                "agyIdle": true,
                crate::services::session_state_machine::INTERRUPTED_KEY: turn_ended,
                crate::services::session_state_machine::PRESERVE_ERROR_KEY: true,
            }),
        ),
        // OSC 9;4 进度是独立徽章通道（F5.1），由 apply_osc_progress_signal 落盘到
        // 旁路存储，**绝不进状态机**。这里显式吞掉，既修复非穷尽匹配，也防止
        // 未来误把 Progress 接进状态跃迁、覆盖 hook 权威。
        OscSignal::Progress { .. } => return,
    };
    sm.on_event_with_channel(session_id, &event, None, &payload, EventChannel::Osc);
}

impl TerminalService {
    /// 获取所有会话状态
    ///
    /// 附带清理过期 dead_buffers（搭便车，前端周期性调用此方法）
    pub fn get_all_status(&self) -> Result<Vec<SessionStatusInfo>> {
        // 主动清理过期 dead_buffers（>5 分钟），防止内存泄漏
        if let Ok(mut dead) = self.dead_buffers.lock() {
            dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
        }
        if let Ok(mut suppressed) = self.cold_replay_suppressed.lock() {
            suppressed.retain(|_, at| at.elapsed().as_secs() < 300);
        }

        let sessions = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?;
        Ok(sessions
            .iter()
            .map(|(id, session)| {
                let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
                let elapsed = session
                    .last_output_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed();

                // 基于时间的状态修正
                // 阶段 2.8：8s 超时降级仅作用于 PTY 推断出的 legacy Active，
                // 不覆盖 ToolRunning/Compacting/WaitingInput/Error/Idle/Exited
                // （这些状态由 hook 主导，由状态机定夺）。
                let adjusted_status = match status {
                    SessionStatus::Active if elapsed.as_secs() > 8 => SessionStatus::Idle,
                    other => other,
                };

                build_session_status_info(
                    id.clone(),
                    adjusted_status,
                    current_epoch_millis().saturating_sub(elapsed.as_millis() as u64),
                    Some(session.process.pid()),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .to_owned(),
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(session.runtime_kind.as_str()),
                    session.wsl_distro.as_deref(),
                    Some(&self.status_source_store),
                )
            })
            .collect())
    }

    /// 获取单个会话状态；退出后 5 分钟内可从 dead buffer 查询最终状态。
    pub fn get_session_status(&self, session_id: &str) -> Result<Option<SessionStatusInfo>> {
        if let Ok(sessions) = self.sessions.lock() {
            if let Some(session) = sessions.get(session_id) {
                let status = *session.status.lock().unwrap_or_else(|e| e.into_inner());
                let elapsed = session
                    .last_output_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed();
                let adjusted_status = match status {
                    SessionStatus::Active if elapsed.as_secs() > 8 => SessionStatus::Idle,
                    other => other,
                };
                return Ok(Some(build_session_status_info(
                    session_id.to_string(),
                    adjusted_status,
                    current_epoch_millis().saturating_sub(elapsed.as_millis() as u64),
                    Some(session.process.pid()),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .to_owned(),
                    self.state_machine
                        .lock()
                        .ok()
                        .and_then(|guard| guard.as_ref().cloned())
                        .as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_warning_store),
                    Some(session.runtime_kind.as_str()),
                    session.wsl_distro.as_deref(),
                    Some(&self.status_source_store),
                )));
            }
        }

        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.created_at.elapsed().as_secs() < 300);
        Ok(dead.get(session_id).map(|entry| {
            build_session_status_info(
                session_id.to_string(),
                SessionStatus::Exited,
                entry.last_output_at,
                entry.pid,
                entry
                    .exit_code
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .to_owned(),
                self.state_machine
                    .lock()
                    .ok()
                    .and_then(|guard| guard.as_ref().cloned())
                    .as_ref(),
                Some(&self.osc_progress_store),
                Some(&self.resource_policy_store),
                Some(&self.job_memory_warning_store),
                None,
                None,
                Some(&self.status_source_store),
            )
        }))
    }

    /// 由 SessionStateMachine listener 调用，把 hook 决定的新 status 写回
    /// 该 session 的 status Mutex 并通过 `TERMINAL_STATUS` 事件推给前端。
    ///
    /// 这是端到端能通的关键：状态机内部更新后必须落到 session 上，前端才能看到。
    /// 找不到 session（已退出 / 不存在）静默忽略。
    pub fn apply_hook_status(&self, session_id: &str, new_status: SessionStatus) {
        let (pid, runtime_kind, wsl_distro) = {
            let Ok(sessions) = self.sessions.lock() else {
                return;
            };
            let Some(session) = sessions.get(session_id) else {
                return;
            };
            // 写入 status Mutex（沿用 PTY read 线程的 lock 模式）
            if let Ok(mut s) = session.status.lock() {
                *s = new_status;
                note_status_source(&self.status_source_store, session_id, StatusSource::Hook);
                *session
                    .hook_updated_at
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            }
            (
                session.process.pid(),
                session.runtime_kind.clone(),
                session.wsl_distro.clone(),
            )
        };

        // 推给前端（仿 PTY read 线程的 emit 节流块，但这里不节流，hook 事件本身就是节点）
        if let Some(emitter) = self.emitter.read().as_ref() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = emitter.emit(
                    EV::TERMINAL_STATUS,
                    serde_json::to_value(build_session_status_info(
                        session_id.to_string(),
                        new_status,
                        current_epoch_millis(),
                        Some(pid),
                        None,
                        self.state_machine
                            .lock()
                            .ok()
                            .and_then(|guard| guard.as_ref().cloned())
                            .as_ref(),
                        Some(&self.osc_progress_store),
                        Some(&self.resource_policy_store),
                        Some(&self.job_memory_warning_store),
                        Some(runtime_kind.as_str()),
                        wsl_distro.as_deref(),
                        Some(&self.status_source_store),
                    ))
                    .unwrap_or_default(),
                );
            }));
        }
    }
}

#[cfg(test)]
#[path = "status_source_tests.rs"]
mod status_source_tests;
