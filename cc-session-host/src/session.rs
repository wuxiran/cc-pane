//! 单个会话的宿主状态：进程、写入通道、输出缓冲与流控闸门。

use super::output_flow::OutputFlowGate;
use super::output_subscribe::OutputSubscribers;
use super::plain_output::OutputBuffer;
use super::replay::{ReplayBuffer, LIVE_OUTPUT_MAX_BYTES, LIVE_OUTPUT_MAX_LINES};
use super::writer::WriterCommand;
use cc_pty::{PtyProcess, ReaderIoWatch};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

/// A session's exit code, filled by its wait thread when the process is reaped.
pub type ExitCodeSlot = Arc<Mutex<Option<i32>>>;

/// 生产者暂停（B-1）开关：本地 PTY 会 park，SSH 只记账不 park（见 `output_flow` 模块注释）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowMode {
    Park,
    Disabled,
}

/// 会话的宿主半边：进程、写入通道与输出流状态（纯 PTY / 字节流层面，不含业务字段）。
///
/// 存在 [`super::SessionHost`] 的会话表里；与之配对的业务字段在 core 的 `SessionMeta`
/// （`TerminalService.session_meta`）。两张表只经由 `SessionTablesGuard` 成对增删。
/// 字段公开给业务层读（状态、归档、kill 拆除序列要和业务步骤交错，见 `TerminalService::kill`）。
/// A quiet read alone is normal. Only unanswered input permits one recovery probe.
pub struct HostSession {
    pub process: Arc<dyn PtyProcess>,
    pub writer_tx: mpsc::SyncSender<WriterCommand>,
    pub exit_code: ExitCodeSlot,
    pub last_output_at: Arc<Mutex<Instant>>,
    /// reader 线程取消标志：kill() 设置为 true，reader 线程检查后退出
    pub cancelled: Arc<AtomicBool>,
    /// 输出缓冲区（ANSI 已剥离的纯文本行）
    pub output_buffer: Arc<Mutex<OutputBuffer>>,
    /// attach-existing 时重建屏幕用的原始 VT 缓冲
    pub replay_buffer: Arc<Mutex<ReplayBuffer>>,
    /// 投递记账（B-5）：已 emit 但前端未确认的字节数，Stage 3 的暂停水位输入。
    pub output_flow: Arc<OutputFlowGate>,
    /// reader 心跳：把「卡在 read()」和 gate park 分开。
    pub reader_watch: Arc<ReaderIoWatch>,
    /// 按 seq 续订输出的订阅表（P12）；锁在 replay 锁之内拿。
    pub subscribers: Arc<Mutex<OutputSubscribers>>,
}

impl HostSession {
    /// 通知 reader 线程停止并唤醒可能正 park 的它（kill / cleanup_all 的宿主步骤）。
    ///
    /// 拆除释放（B-1）**必须在置 cancelled 之后**——被唤醒的 reader 立刻看到取消位并退出，
    /// 而不是回头再去 read() 一个正在拆的 PTY。漏掉这一步，park 中的本地 PTY 会永远卡住。
    pub fn cancel_reader(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.output_flow.release();
    }
}

/// 会话宿主半边与读取 / 合批 / 等待线程共享的状态（进入 [`HostSession`]）。
#[derive(Clone)]
pub struct HostIo {
    pub exit_code: ExitCodeSlot,
    pub last_output_at: Arc<Mutex<Instant>>,
    pub cancelled: Arc<AtomicBool>,
    pub output_buffer: Arc<Mutex<OutputBuffer>>,
    /// 只在宿主内用（读线程 push 经 `push_replay`）；下游走 `SessionHost` 的快照方法。
    pub(crate) replay_buffer: Arc<Mutex<ReplayBuffer>>,
    pub output_flow: Arc<OutputFlowGate>,
    pub reader_watch: Arc<ReaderIoWatch>,
    pub subscribers: Arc<Mutex<OutputSubscribers>>,
}

impl HostIo {
    /// 新会话的宿主状态。`replay_max_bytes` 由调用方按 scrollback 设置算好
    /// （[`super::live_replay_max_bytes`]）——宿主不读设置。
    pub fn new(
        session_id: &str,
        cols: u16,
        rows: u16,
        replay_max_bytes: usize,
        flow: FlowMode,
    ) -> Self {
        let exit_code = Arc::new(Mutex::new(None));
        let last_output_at = Arc::new(Mutex::new(Instant::now()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let output_buffer = Arc::new(Mutex::new(OutputBuffer::with_size(
            LIVE_OUTPUT_MAX_LINES,
            LIVE_OUTPUT_MAX_BYTES,
            cols,
            rows,
        )));
        let replay_buffer = Arc::new(Mutex::new(ReplayBuffer::new(replay_max_bytes)));
        if let Ok(mut replay) = replay_buffer.lock() {
            replay.record_geometry(cols, rows);
        }
        let output_flow = Arc::new(match flow {
            FlowMode::Disabled => OutputFlowGate::disabled(),
            FlowMode::Park => OutputFlowGate::new(),
        });
        output_flow.attach_session_id(session_id);
        let reader_watch = Arc::new(ReaderIoWatch::new());
        let subscribers = Arc::new(Mutex::new(OutputSubscribers::default()));
        Self {
            exit_code,
            last_output_at,
            cancelled,
            output_buffer,
            replay_buffer,
            output_flow,
            reader_watch,
            subscribers,
        }
    }

    pub fn into_host_session(
        self,
        process: Arc<dyn PtyProcess>,
        writer_tx: mpsc::SyncSender<WriterCommand>,
    ) -> HostSession {
        let HostIo {
            exit_code,
            last_output_at,
            cancelled,
            output_buffer,
            replay_buffer,
            output_flow,
            reader_watch,
            subscribers,
        } = self;
        HostSession {
            process,
            writer_tx,
            exit_code,
            last_output_at,
            cancelled,
            output_buffer,
            replay_buffer,
            output_flow,
            reader_watch,
            subscribers,
        }
    }
}

/// 已退出会话保留 5 分钟的缓冲（事后读取输出 / 重放 / 最终状态）。
pub struct DeadBufferEntry {
    pub output_buffer: Arc<Mutex<OutputBuffer>>,
    pub replay_buffer: Arc<Mutex<ReplayBuffer>>,
    /// 与活跃会话同一张订阅表：kill 时读线程可能在 bury 之后还 push 尾段，dead 条目上的
    /// 订阅照样登记，直到读线程退出关表（见 `output_subscribe` 模块注释）。
    pub subscribers: Arc<Mutex<OutputSubscribers>>,
    pub created_at: Instant,
    pub exit_code: Arc<Mutex<Option<i32>>>,
    pub pid: Option<u32>,
    pub last_output_at: u64,
}

impl DeadBufferEntry {
    /// 与各读取路径的懒清理同一口径：超过 5 分钟即过期。
    pub(super) fn is_fresh(&self) -> bool {
        self.created_at.elapsed().as_secs() < 300
    }
}

/// 已退出会话的最终状态（`dead_buffers` 条目的值拷贝）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadSessionInfo {
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub last_output_at: u64,
}
