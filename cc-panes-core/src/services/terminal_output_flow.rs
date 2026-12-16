//! 终端输出投递记账（docs/71 §9.2 缺口 B-5）。
//!
//! 记录"已 emit 但前端尚未消化"的字节数，让上游第一次看得见下游的消费速度。
//!
//! # 为什么不能用合批 channel 的深度当水位
//!
//! `TauriEmitter::emit`（src-tauri/src/emitter.rs:22-27）序列化后投递即返回，
//! **不阻塞**；`WsEmitter::emit` 满时 `try_send` 失败即丢，也不阻塞。两条路径下
//! 合批线程都能持续排空，channel 深度恒为 ~0——WebView 卡住时积压全在 Tauri IPC
//! 队列里，对我们完全不可见。所以水位只能是"已 emit 未 ACK 的字节数"。
//!
//! # 记账形式
//!
//! 累计值 + max-merge（照 Orca `src/main/ipc/pty.ts:3044-3074`）：天然幂等、容忍
//! 乱序、丢一条自愈。增量 ACK 会让每次丢包变成永久债务。
//!
//! seq 与 `ReplayBuffer::pushed_seq` 同源（terminal_service.rs:803），单位是会话
//! 起点以来的累计 **raw UTF-8 字节**，且保证落 chunk 边界。
//!
//! # 生产者暂停（Stage 3）
//!
//! 水位超过 HIGH 时 reader 线程停止调 `read()`：PTY 内核缓冲填满后，刷屏的子进程
//! 阻塞在自己的 `write()` 上——刷屏的程序被自己的输出限速，正是想要的结果。不这么
//! 做就只剩「无界内存」或「丢数据」两条路，都更差。
//!
//! 三个配套细节缺一个就是永久卡死（Orca 源码注释逐条写明）：
//!
//! - **宽滞回** HIGH/LOW 差 8 倍（`pty-producer-flow-control.ts:8-9`）：deliberate，
//!   防止排空中的队列每个 flush 切片 flap 一次 pause/resume。
//! - **失效重断言** 5s（`session-producer-pause.ts:5`）：park 到点自动放行，仍高于
//!   HIGH 才重新 park。没有它，一条丢失的 ACK 就是永久静默的终端。
//! - **拆除释放**：kill/exit 必须唤醒 park 中的 reader，否则留在 paused 的本地 PTY
//!   会永远卡住（`PtyProducerFlowController::release` 注释）。
//!
//! SSH **不 park**：同主机多终端共享一个 ssh2 Session（`ssh_terminal_service.rs:29`），
//! libssh2 把 channel 复用在一条传输上，停读一个会阻塞共享传输拖垮其他终端；且
//! keepalive 只在 `read()` 的 WouldBlock 分支里发（`:156-158`，15s），park 超时即掉线。
//! SSH 走 `OutputFlowGate::disabled()`，只记账、不 park，超水位靠有界通道整段丢弃。

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tracing::warn;

/// killswitch：置 false 全局停用生产者暂停（记账与有界通道不受影响）。
///
/// 照 Orca `src/main/ipc/pty.ts:311` 的 `PRODUCER_FLOW_CONTROL_ENABLED`——终端流控
/// 出问题的表现是花屏/卡死/静默，都是用户强感知，翻常量重编比回滚整版安全。
pub const PRODUCER_FLOW_CONTROL_ENABLED: bool = true;

/// 超过此水位暂停读取 PTY。
pub const PRODUCER_FLOW_HIGH_WATERMARK_BYTES: u64 = 256 * 1024;
/// 跌破此水位恢复读取。与 HIGH 差 8 倍是刻意的滞回，见模块注释。
pub const PRODUCER_FLOW_LOW_WATERMARK_BYTES: u64 = 32 * 1024;
/// park 的单次上限：到点无条件放行一轮，仍超 HIGH 会重新 park。
pub const PRODUCER_PAUSE_FAILSAFE: Duration = Duration::from_secs(5);
/// 连续这么多次失效超时后判定回执链路已死，发 desync 让前端整屏重建（Stage 4）。
///
/// 2 × 5s = 10s 静默才动手，与 Orca 的 `PTY_DELIVERY_HEAL_MIN_ACK_SILENCE_MS`
/// （`src/main/ipc/pty.ts:2679`）同量级。偶发一次超时是洪流下的正常抖动，不该
/// 惊动用户；连续多次才是"没人在消费"。
pub const FAILSAFE_TIMEOUTS_BEFORE_DESYNC: u64 = 2;

/// 交互窗口：距上次键盘输入这么久之内的输出算"回显"。
///
/// 照 Orca `src/main/ipc/pty.ts:2681-2682`。**不动全局 16ms 合批窗口**——那是防
/// WKWebView 主线程死锁的（Orca 跑 Chromium 没有这个约束），加一条快路比调全局
/// 参数安全得多。
pub const INTERACTIVE_OUTPUT_WINDOW: Duration = Duration::from_millis(100);
/// 单批不超过这么多**字节**才走快路。超过就是程序在刷屏，不是回显。
///
/// 用字节而非字符：这是启发式阈值，不值得为它每批做一次 O(n) 的 UTF-8 扫描。
/// 多字节文本会让实际字符阈值偏小——偏保守的方向，正合适。
pub const INTERACTIVE_OUTPUT_MAX_BYTES: usize = 1024;

/// 单会话投递水位快照（诊断命令 / 卡住时对照前端 ACK）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputFlowDiagnostics {
    pub session_id: String,
    pub sent_seq: u64,
    pub acked_seq: u64,
    pub in_flight_bytes: u64,
    pub ever_acked: bool,
    pub parked: bool,
    pub park_enabled: bool,
    pub pause_count: u64,
    /// 当前连续 failsafe 超时次数（正常唤醒会清零）。
    pub failsafe_count: u64,
    pub ack_silence_ms: Option<u64>,
    /// 距上次 `read()` 成功返回的毫秒。None = 还没读到过。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_ok_ms_ago: Option<u64>,
    /// 当前这次 `read()` 已阻塞的毫秒。None = 没在 read 里。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader_blocked_ms: Option<u64>,
    /// ConPTY 楔死时自动 resize 踢了一脚的次数。
    #[serde(default)]
    pub conpty_kick_count: u64,
    #[serde(default)]
    pub reader_alive: Option<bool>,
    #[serde(default)]
    pub reader_panicked: bool,
    #[serde(default)]
    pub reader_phase: Option<String>,
    #[serde(default)]
    pub reader_phase_age_ms: Option<u64>,
}

/// 一次 `park_if_paused` 的结局。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkOutcome {
    /// 本来就没暂停（含 SSH 的 disabled gate）。
    NotParked,
    /// 被 ACK 排空或拆除释放唤醒——正常路径。
    Resumed,
    /// 失效超时到点放行一轮，但还没到判定链路死亡的程度。
    TimedOut,
    /// 连续多轮超时：回执链路已死，调用方应发 desync 让前端从快照重建。
    Stalled,
}

/// 单会话的投递记账。
pub struct OutputFlowGate {
    /// 最后一次 emit 出去的 chunk 末尾 seq。
    sent_seq: AtomicU64,
    /// 前端确认已消化（解析完**或**被丢弃）到的 seq。
    acked_seq: AtomicU64,
    /// 是否收到过任何 ACK。
    ///
    /// Stage 3 的闸门必须靠它降级：web 模式没有 ACK 通道、旧版前端不认这条命令，
    /// 这些客户端一个 ACK 都不会发。若照样按 in-flight 判定，窗口会立刻关死并把
    /// 生产者永久暂停——同 Orca 的 dispatcher-ready 看门狗
    /// （`src/main/ipc/pty.ts:2671-2672`：握手没到就强制放行，免得丢失的握手变成永久 hold）。
    ever_acked: AtomicBool,
    /// 最近一次 ACK 时刻，供 Stage 4 的卡死看门狗判静默时长。
    last_ack_at: Mutex<Option<Instant>>,
    /// 本会话是否参与生产者暂停。SSH 恒 false（见模块注释）。
    park_enabled: bool,
    /// reader 线程的 park 闸门。`true` = 应当暂停读取。
    ///
    /// 用 Condvar 而非轮询：ACK 到达时要立刻唤醒，睡固定间隔会给每次恢复凭空加
    /// 一截延迟。锁里只放一个 bool，临界区短到不值得担心争用。
    parked: Mutex<bool>,
    park_signal: Condvar,
    /// 观测计数：park 过多少次。诊断 flap 用（滞回失效会让它飙升）。
    pause_count: AtomicU64,
    /// 单次 park 的上限。生产恒为 `PRODUCER_PAUSE_FAILSAFE`，测试可缩短。
    failsafe: Duration,
    /// 连续失效超时次数。任何一次正常唤醒都清零——只有"持续没人消费"才累加。
    consecutive_failsafe_timeouts: AtomicU64,
    /// 最近一次键盘输入时刻，供交互快路判定"这批输出是不是回显"。
    last_input_at: Mutex<Option<Instant>>,
    /// park / failsafe 日志限频。
    last_park_warn_at: Mutex<Option<Instant>>,
    /// 仅诊断日志用；没有也不影响闸门。
    session_id: Mutex<Option<String>>,
    /// PTY resize 后待随下一批输出下发的网格（`cols << 16 | rows`，0 = 无）。
    ///
    /// 镜像客户端（iPad / 手机）必须按 PTY 的实际网格回放 VT 流——Ink 的光标
    /// 上移/擦行依赖列宽。尺寸随输出走而不是另起一个事件：SIGWINCH 后 TUI 的
    /// 重绘字节本就紧跟着到，客户端在写这批字节前换网格，顺序天然正确；也不
    /// 新增跨 daemon 事件名（契约表不变，旧客户端忽略多出的字段）。
    pending_geometry: AtomicU32,
}

impl Default for OutputFlowGate {
    fn default() -> Self {
        Self::new()
    }
}

impl OutputFlowGate {
    /// 本地 / WSL：参与生产者暂停。
    pub fn new() -> Self {
        Self::with_park(PRODUCER_FLOW_CONTROL_ENABLED)
    }

    /// SSH：只记账，永不 park（见模块注释）。
    pub fn disabled() -> Self {
        Self::with_park(false)
    }

    fn with_park(park_enabled: bool) -> Self {
        Self::with_failsafe(park_enabled, PRODUCER_PAUSE_FAILSAFE)
    }

    /// 失效超时可注入：验证"到点放行 + 重断言"不该靠置 `cancelled` 取巧
    /// （那走的是另一条分支），也不该让测试真睡 5 秒。
    #[cfg(test)]
    fn with_test_failsafe(failsafe: Duration) -> Self {
        Self::with_failsafe(true, failsafe)
    }

    fn with_failsafe(park_enabled: bool, failsafe: Duration) -> Self {
        Self {
            failsafe,
            sent_seq: AtomicU64::new(0),
            acked_seq: AtomicU64::new(0),
            ever_acked: AtomicBool::new(false),
            last_ack_at: Mutex::new(None),
            park_enabled,
            parked: Mutex::new(false),
            park_signal: Condvar::new(),
            pause_count: AtomicU64::new(0),
            consecutive_failsafe_timeouts: AtomicU64::new(0),
            last_input_at: Mutex::new(None),
            last_park_warn_at: Mutex::new(None),
            session_id: Mutex::new(None),
            pending_geometry: AtomicU32::new(0),
        }
    }

    /// PTY resize 成功后调用：下一批 emit 的输出带上新网格。连续 resize 只留最后一次。
    pub fn note_geometry(&self, cols: u16, rows: u16) {
        let packed = (u32::from(cols) << 16) | u32::from(rows);
        if packed != 0 {
            self.pending_geometry.store(packed, Ordering::Release);
        }
    }

    /// 合批线程 emit 前取走待下发的网格（取一次即清）。
    pub fn take_geometry(&self) -> Option<crate::models::TerminalGeometry> {
        match self.pending_geometry.swap(0, Ordering::AcqRel) {
            0 => None,
            packed => Some(crate::models::TerminalGeometry {
                cols: (packed >> 16) as u16,
                rows: (packed & 0xFFFF) as u16,
            }),
        }
    }

    /// reader / 诊断日志带上 session id；闸门逻辑不依赖它。
    pub fn attach_session_id(&self, session_id: &str) {
        if let Ok(mut slot) = self.session_id.lock() {
            *slot = Some(session_id.to_string());
        }
    }

    /// 用户按键时调用。合批线程据此把紧随其后的小批输出判为回显走快路。
    pub fn note_input(&self) {
        if let Ok(mut slot) = self.last_input_at.lock() {
            *slot = Some(Instant::now());
        }
    }

    /// `window` 内是否有过用户输入（焦点上报不算，见 `note_user_input`）。
    /// 状态推断据此区分「用户触发的输出」与 resize / 聚焦重绘这类无人触发的输出。
    pub fn input_within(&self, window: Duration) -> bool {
        self.last_input_at
            .lock()
            .ok()
            .and_then(|slot| *slot)
            .is_some_and(|at| at.elapsed() <= window)
    }

    /// 这批输出是否该绕过合批窗口立即刷出。
    ///
    /// 判据两条同时成立：紧跟在一次按键之后（100ms 内）**且**足够小（≤1KB）。
    /// 大批量即便紧跟按键也不算——那是程序被按键触发后开始刷屏，合批才是对的。
    pub fn is_interactive_echo(&self, batch_bytes: usize) -> bool {
        if batch_bytes == 0 || batch_bytes > INTERACTIVE_OUTPUT_MAX_BYTES {
            return false;
        }
        self.last_input_at
            .lock()
            .ok()
            .and_then(|slot| *slot)
            .is_some_and(|at| at.elapsed() <= INTERACTIVE_OUTPUT_WINDOW)
    }

    /// 合批线程 emit 之后调用。`None` 表示该批没有 seq 坐标（ReplayBuffer 锁失败、
    /// 或轮询降级路径），这类字节不计 in-flight，前端也就不需要为它们回执。
    pub fn note_sent(&self, end_seq: Option<u64>) {
        let Some(end_seq) = end_seq else { return };
        // fetch_max：合批线程是唯一写者，但用 max 语义可防 seq 回绕/重放把游标拽回去。
        self.sent_seq.fetch_max(end_seq, Ordering::AcqRel);
        self.reevaluate_park();
    }

    /// 收到前端回执。返回本次新确认的字节数（0 = 重复或过期的 ACK）。
    pub fn note_acked(&self, processed_end_seq: u64) -> u64 {
        self.ever_acked.store(true, Ordering::Release);
        if let Ok(mut slot) = self.last_ack_at.lock() {
            *slot = Some(Instant::now());
        }
        // 夹到 sent_seq：损坏或超前的 payload 不能把 in-flight 拖成负数
        // （Orca `pty.ts:3050-3053` 同款钳制）。
        let sent = self.sent_seq.load(Ordering::Acquire);
        let capped = processed_end_seq.min(sent);
        let previous = self.acked_seq.fetch_max(capped, Ordering::AcqRel);
        self.reevaluate_park();
        capped.saturating_sub(previous)
    }

    /// 按当前水位更新 park 状态。**滞回**：只在越过 HIGH 时 park、跌破 LOW 时放行，
    /// 中间区带保持原状——否则排空过程中每个 flush 切片都会 flap 一次。
    fn reevaluate_park(&self) {
        if !self.park_enabled {
            return;
        }
        // 从未收到过 ACK = 对端没有回执能力（web 模式 / 旧前端）。此时 in_flight
        // 只会单调涨，按它判定会把窗口一开局就关死、生产者永久暂停。同 Orca 的
        // dispatcher-ready 看门狗：握手没到就强制放行。
        if !self.ever_acked.load(Ordering::Acquire) {
            return;
        }
        let in_flight = self.in_flight();
        let Ok(mut parked) = self.parked.lock() else {
            return;
        };
        if *parked {
            if in_flight < PRODUCER_FLOW_LOW_WATERMARK_BYTES {
                *parked = false;
                self.park_signal.notify_all();
            }
        } else if in_flight > PRODUCER_FLOW_HIGH_WATERMARK_BYTES {
            *parked = true;
            self.pause_count.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn warn_flow(&self, kind: &str, rate_limited: bool) {
        if rate_limited {
            let Ok(mut last) = self.last_park_warn_at.lock() else {
                return;
            };
            if let Some(at) = *last {
                if at.elapsed() < Duration::from_secs(5) {
                    return;
                }
            }
            *last = Some(Instant::now());
        }
        let session = self
            .session_id
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_else(|| "?".to_string());
        warn!(
            "[output-flow] session={} {} in_flight_bytes={} ever_acked={} failsafe_count={} pause_count={}",
            session,
            kind,
            self.in_flight(),
            self.ever_acked(),
            self.consecutive_failsafe_timeouts.load(Ordering::Relaxed),
            self.pause_count(),
        );
    }

    /// reader 线程在每次 `read()` 之前调用：若处于暂停态则阻塞在此。
    ///
    /// 返回时保证以下之一成立：未暂停、水位已跌破 LOW、失效超时到点、或
    /// `cancelled` 已置位。**超时后无条件返回一轮**——即便水位仍高：一条丢失的
    /// ACK 不能变成永久静默的终端；若确实仍在洪流中，下一轮会重新 park。
    ///
    /// 返回值是**本次 park 的结局**，供 reader 判定是否需要发 desync 自愈
    /// （Stage 4 看门狗）。
    pub fn park_if_paused(&self, cancelled: &AtomicBool) -> ParkOutcome {
        if !self.park_enabled {
            return ParkOutcome::NotParked;
        }
        let Ok(mut parked) = self.parked.lock() else {
            return ParkOutcome::NotParked;
        };
        if !*parked || cancelled.load(Ordering::Relaxed) {
            return ParkOutcome::NotParked;
        }
        // 真正睡进去才算 park 进入；ACK 排空唤醒不打这条。
        self.warn_flow("park-enter", true);
        let deadline = Instant::now() + self.failsafe;
        let mut timed_out_waiting = false;
        while *parked && !cancelled.load(Ordering::Relaxed) {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                timed_out_waiting = true;
                break;
            };
            if remaining.is_zero() {
                timed_out_waiting = true;
                break;
            }
            let Ok((next, timeout)) = self.park_signal.wait_timeout(parked, remaining) else {
                return ParkOutcome::NotParked;
            };
            parked = next;
            if timeout.timed_out() {
                timed_out_waiting = true;
                break;
            }
        }
        // 放行一轮。水位仍高的话，下一次 note_sent 会重新 park（= 失效重断言）。
        *parked = false;
        drop(parked);

        if !timed_out_waiting {
            // 被 ACK 排空或 release 唤醒——正常路径。
            self.consecutive_failsafe_timeouts
                .store(0, Ordering::Release);
            return ParkOutcome::Resumed;
        }
        // 超时 = 这一整个失效窗口里没等到足够的 ACK。偶发一次是洪流下的正常抖动；
        // 连续多次说明回执链路已经断了（前端崩了 / 消息丢了 / WebView 卡死），
        // 此时只靠失效超时会变成"每 5 秒放一小口"的龟速终端，必须让前端整屏重建。
        let streak = self
            .consecutive_failsafe_timeouts
            .fetch_add(1, Ordering::AcqRel)
            + 1;
        if streak >= FAILSAFE_TIMEOUTS_BEFORE_DESYNC {
            self.consecutive_failsafe_timeouts
                .store(0, Ordering::Release);
            ParkOutcome::Stalled
        } else {
            // 单次 failsafe 过去完全静默；龟速模式要靠这条才能从日志里看出来。
            self.warn_flow("failsafe-release", false);
            ParkOutcome::TimedOut
        }
    }

    /// 拆除释放：kill / exit / 会话销毁必须调用，否则 park 中的 reader 永不醒来。
    ///
    /// 调用方**先置 `cancelled` 再调本函数**，这样被唤醒的 reader 立刻看到取消位
    /// 并退出循环，而不是回头又去 `read()` 一个正在拆的 PTY。
    pub fn release(&self) {
        if let Ok(mut parked) = self.parked.lock() {
            *parked = false;
        }
        self.park_signal.notify_all();
    }

    /// 当前是否处于暂停态（测试与诊断用）。
    pub fn is_parked(&self) -> bool {
        self.parked.lock().map(|parked| *parked).unwrap_or(false)
    }

    /// 累计 park 次数。稳态下应远小于 emit 次数；飙升说明滞回没起作用。
    pub fn pause_count(&self) -> u64 {
        self.pause_count.load(Ordering::Relaxed)
    }

    /// 已 emit 但前端尚未确认的字节数。这就是 Stage 3 的水位输入。
    pub fn in_flight(&self) -> u64 {
        let sent = self.sent_seq.load(Ordering::Acquire);
        let acked = self.acked_seq.load(Ordering::Acquire);
        sent.saturating_sub(acked)
    }

    pub fn sent_seq(&self) -> u64 {
        self.sent_seq.load(Ordering::Acquire)
    }

    pub fn acked_seq(&self) -> u64 {
        self.acked_seq.load(Ordering::Acquire)
    }

    /// 是否收到过 ACK。false 表示对端不支持回执，闸门必须降级放行。
    pub fn ever_acked(&self) -> bool {
        self.ever_acked.load(Ordering::Acquire)
    }

    /// 距上次 ACK 的时长；从未收到过 ACK 时返回 `None`。
    pub fn ack_silence(&self) -> Option<Duration> {
        self.last_ack_at
            .lock()
            .ok()
            .and_then(|slot| slot.map(|at| at.elapsed()))
    }

    pub fn failsafe_count(&self) -> u64 {
        self.consecutive_failsafe_timeouts.load(Ordering::Relaxed)
    }

    pub fn park_enabled(&self) -> bool {
        self.park_enabled
    }

    pub fn diagnostics(&self, session_id: &str) -> OutputFlowDiagnostics {
        OutputFlowDiagnostics {
            session_id: session_id.to_string(),
            sent_seq: self.sent_seq(),
            acked_seq: self.acked_seq(),
            in_flight_bytes: self.in_flight(),
            ever_acked: self.ever_acked(),
            parked: self.is_parked(),
            park_enabled: self.park_enabled(),
            pause_count: self.pause_count(),
            failsafe_count: self.failsafe_count(),
            ack_silence_ms: self.ack_silence().map(|elapsed| elapsed.as_millis() as u64),
            last_read_ok_ms_ago: None,
            reader_blocked_ms: None,
            conpty_kick_count: 0,
            reader_alive: None,
            reader_panicked: false,
            reader_phase: None,
            reader_phase_age_ms: None,
        }
    }
}

#[cfg(test)]
#[path = "terminal_output_flow_tests.rs"]
mod tests;
