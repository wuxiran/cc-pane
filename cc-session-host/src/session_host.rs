//! [`SessionHost`]：宿主状态（活跃会话表、dead_buffers、输入锁、输出 sink）与宿主 API。

use super::exit_hook::ExitHook;
use super::exit_waiter::ExitWaiter;
use super::output_batcher::OutputBatcher;
use super::output_flow::OutputFlowDiagnostics;
use super::output_observer::OutputObserver;
use super::output_reader::{OutputReader, OUTPUT_BATCH_CHANNEL_CAPACITY};
use super::output_sink::OutputSink;
use super::output_subscribe::{
    self, subscription_start, OutputSubscribers, Subscription, SUBSCRIPTION_QUEUE_CAPACITY,
};
use super::plain_output::OutputBuffer;
use super::replay::{
    ReplayBuffer, DEAD_OUTPUT_MAX_BYTES, DEAD_OUTPUT_MAX_LINES, DEAD_REPLAY_MAX_BYTES,
};
use super::session::{DeadBufferEntry, DeadSessionInfo, HostIo, HostSession};
use super::spawn_source::SpawnSource;
use super::writer::{
    summarize_input_bytes, write_via_writer_tx, WriterCommand, TERMINAL_WRITE_CHUNK_SIZE,
};
use crate::models::{
    StoreCheckpointOutcome, TerminalCheckpoint, TerminalOutputFlowStat, TerminalRecoverySnapshot,
    TerminalReplaySnapshot,
};
use anyhow::{anyhow, Result};
use cc_pty::{PtyProcess, PtySpawnResult};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{mpsc, Arc, LockResult, Mutex, MutexGuard, RwLock};
use std::time::Instant;
use tracing::debug;

/// 活跃会话表（宿主半边）。
pub type HostSessions = HashMap<String, HostSession>;

/// 持有活跃会话表的锁。业务层需要「host + meta」原子视图时，先拿它再拿自己的 meta 表。
pub type HostSessionsGuard<'a> = MutexGuard<'a, HostSessions>;

/// 启动会话线程所需的宿主材料（[`SessionHost::start_threads`]）。
pub struct SpawnSpec {
    pub session_id: String,
    pub process: Arc<dyn PtyProcess>,
    pub reader: Box<dyn Read + Send>,
    pub writer_tx: mpsc::SyncSender<WriterCommand>,
    pub io: HostIo,
    #[cfg(windows)]
    pub disable_sanitize: bool,
}

/// [`SessionHost::start_threads`] 的失败原因。
#[derive(Debug)]
pub enum StartThreadsError {
    /// 尚未 [`SessionHost::set_sink`]。
    NoSink,
    /// OS 线程分配失败；`stage` 是线程名（"output batcher" / "reader" / "process waiter"）。
    ThreadSpawn {
        stage: &'static str,
        error: std::io::Error,
    },
}

fn epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 一个会话的输出句柄（与 `HostSession` / dead 条目共享同一份 Arc）。
#[derive(Clone)]
struct OutputStream {
    replay_buffer: Arc<Mutex<ReplayBuffer>>,
    subscribers: Arc<Mutex<OutputSubscribers>>,
}

/// 会话宿主：PTY 字节流层面的全部状态与操作，不含任何业务字段（CLI、状态、启动来源……）。
///
/// # 锁顺序
///
/// 宿主自己的锁：`sessions` → 会话内部 `Arc<Mutex<..>>`（output / replay 缓冲）→
/// `dead_buffers`；`sessions` → `output_streams` → 会话订阅表；`input_mutexes` 只单独上锁。宿主方法从不回调业务代码，也从不在持有
/// 宿主锁时拿业务锁。
///
/// 业务层（`TerminalService`）把宿主放在自己的锁序中间：
///
/// ```text
/// cancelled_launches → SessionHost.sessions → session_meta → 会话内部锁 / dead_buffers
/// ```
///
/// 做法是 [`Self::lock_sessions`] 交出宿主会话表的 guard，业务层在持有它时再锁自己的
/// `session_meta`（`SessionTablesGuard`），成对登记 / 移除两半；登记前它已持有
/// `cancelled_launches`，取消与登记的原子性因此不变。持有该 guard 时只能调用接收
/// guard / `HostSession` 的方法（例如 [`Self::bury`]），不能再调用会自己锁 `sessions`
/// 的方法——std `Mutex` 不可重入。
#[derive(Default)]
pub struct SessionHost {
    sessions: Mutex<HostSessions>,
    /// 已退出会话的缓冲区，保留 5 分钟供事后读取
    dead_buffers: Mutex<HashMap<String, DeadBufferEntry>>,
    /// 起过读线程、尚未 bury 的会话的输出句柄（replay + 订阅表）。`subscribe` 先查这里：
    /// kill 先把会话摘出 `sessions`、之后才 `bury`，这张表覆盖两步之间的空档——读线程
    /// 此时还可能 push。`bury` 先插 dead 条目再摘这里，`subscribe` 先查这里再查 dead，
    /// 所以任一时刻至少有一处查得到。
    output_streams: Mutex<HashMap<String, OutputStream>>,
    /// 每个 session 独立串行化所有输入写入，避免键盘输入、粘贴和 submit 互相交错。
    input_mutexes: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// 读线程 / 合批线程 / 退出线程共用的输出出口；每个会话在启动线程时取一份。
    sink: RwLock<Option<Arc<dyn OutputSink>>>,
}

impl SessionHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_sink(&self, sink: Arc<dyn OutputSink>) {
        *self.sink.write().unwrap_or_else(|e| e.into_inner()) = Some(sink);
    }

    fn sink(&self) -> Option<Arc<dyn OutputSink>> {
        self.sink.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    // ============ 会话表 ============

    /// 拿宿主会话表的锁（锁顺序见类型文档）。
    pub fn lock_sessions(&self) -> LockResult<HostSessionsGuard<'_>> {
        self.sessions.lock()
    }

    /// 同上，中毒时照常取出内部数据。
    pub fn lock_sessions_recover(&self) -> HostSessionsGuard<'_> {
        self.sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// 活跃会话的进程句柄；会话不存在或表锁中毒时为 `None`。
    pub fn process(&self, session_id: &str) -> Option<Arc<dyn PtyProcess>> {
        Some(self.sessions.lock().ok()?.get(session_id)?.process.clone())
    }

    // ============ 进程 ============

    /// 按来源拿到会话进程：`Local` 由宿主起本机 PTY，`Prespawned` 原样接管。
    ///
    /// 只产出进程与读写端，不登记、不起线程——调用方在登记会话（取消检查在锁内）
    /// 之后才 [`Self::start_threads`]，两步之间的顺序不能并成一步。
    pub fn spawn_process(&self, source: SpawnSource) -> Result<PtySpawnResult> {
        match source {
            SpawnSource::Local(config) => cc_pty::spawn_pty(config),
            SpawnSource::Prespawned(spawned) => Ok(spawned),
        }
    }

    // ============ 线程 ============

    /// 依次启动合批、读取、等待退出三个线程。
    ///
    /// `observers` 在合批线程起来之后、读线程之前构造；`exit_hooks` 在读线程起来之后、
    /// 等待线程之前构造——与拆分前内联代码的执行顺序一致（某一步线程起不来时，
    /// 后面的业务构造不会发生）。
    pub fn start_threads(
        &self,
        spec: SpawnSpec,
        observers: impl FnOnce() -> Vec<Box<dyn OutputObserver>>,
        exit_hooks: impl FnOnce() -> Vec<Box<dyn ExitHook>>,
    ) -> std::result::Result<(), StartThreadsError> {
        let SpawnSpec {
            session_id,
            process,
            reader,
            writer_tx,
            io,
            #[cfg(windows)]
            disable_sanitize,
        } = spec;
        let HostIo {
            exit_code,
            last_output_at: _,
            cancelled,
            output_buffer,
            replay_buffer,
            output_flow,
            reader_watch,
            subscribers,
        } = io;
        let sink = self.sink().ok_or(StartThreadsError::NoSink)?;
        let session_pid = process.pid();
        let stream = OutputStream {
            replay_buffer: Arc::clone(&replay_buffer),
            subscribers: Arc::clone(&subscribers),
        };
        // 启动输出批量合并线程（减少 IPC 事件频率，防止 WKWebView 主线程死锁）
        // 策略：≥16KB 或固定截止时间刷出；普通输出 16ms，键盘交互期间 2ms。
        // 每个 chunk 附带 ReplayBuffer 记账的 end seq（同一字节流同一计数，M3b-2）；
        // 合批时取批内最后一个 chunk 的 end seq，emit 是整数个 read-chunk 拼接，
        // 前端见到的任何 endSeq 必落 chunk 边界。
        // 有界兜底（B-1）：生产者暂停是主机制，正常情况下根本触不到这个上限；
        // 它只在 pause 被关掉、对端无回执能力、或洪流快过闸门反应时兜底。容量与
        // WS 层对齐（ws_emitter.rs SESSION_CHANNEL_CAPACITY = 256）。
        //
        // **发送端必须 try_send 而非阻塞 send**：reader 线程一旦阻塞在 send() 里就
        // 看不到 cancelled（循环顶部才检查），kill 会话会挂起。
        let (batch_tx, batch_rx) =
            mpsc::sync_channel::<(String, Option<u64>)>(OUTPUT_BATCH_CHANNEL_CAPACITY);
        // 读线程与合批线程共用同一个 sink：输出批和 desync 走同一出口。
        let batch_thread = OutputBatcher {
            session_id: session_id.clone(),
            sink: sink.clone(),
            output_flow: output_flow.clone(),
            receiver: batch_rx,
        }
        .spawn()
        .map_err(|error| StartThreadsError::ThreadSpawn {
            stage: "output batcher",
            error,
        })?;

        let observers = observers();

        // 启动读取线程（含 UTF-8 安全；业务逐 chunk 逻辑在 observers 里）
        let reader_thread = OutputReader {
            session_id: session_id.clone(),
            reader,
            batch_tx,
            writer_tx,
            sink: sink.clone(),
            cancelled,
            output_buffer,
            replay_buffer,
            output_flow: output_flow.clone(),
            watch: reader_watch,
            subscribers,
            observers,
            #[cfg(windows)]
            disable_sanitize,
        }
        .spawn()
        .map_err(|error| StartThreadsError::ThreadSpawn {
            stage: "reader",
            error,
        })?;
        // 读线程起来了才登记（起不来就不会有输出，也就不需要摘表后的订阅入口）。
        self.output_streams
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(session_id.clone(), stream);

        let hooks = exit_hooks();

        // 启动等待线程
        ExitWaiter {
            session_id,
            process,
            pid: session_pid,
            reader_thread,
            batch_thread,
            sink,
            exit_code,
            output_flow,
            hooks,
        }
        .spawn()
        .map_err(|error| StartThreadsError::ThreadSpawn {
            stage: "process waiter",
            error,
        })?;
        Ok(())
    }

    // ============ 输入 ============

    /// 分块写入（防止 ConPTY/ink 丢字符）。调用方负责先拿 [`Self::input_lock`]
    /// （代答 / SSH 自动应答等绕过输入锁的路径除外）。
    ///
    /// 写入由每个 session 独立 writer 线程执行，避免一个假死 SSH 写入
    /// 阻塞全局 sessions 锁并拖住其他窗口。
    pub fn write(&self, session_id: &str, data: &str) -> Result<()> {
        let bytes = data.as_bytes();
        let chunks: Vec<&[u8]> = bytes.chunks(TERMINAL_WRITE_CHUNK_SIZE).collect();
        debug!(
            session_id = %session_id,
            chunk_count = chunks.len(),
            input = %summarize_input_bytes(bytes),
            "terminal-input.trace service.write"
        );
        let writer_tx = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| session.writer_tx.clone())
                .ok_or_else(|| anyhow!("Session not found: {}", session_id))?
        };

        for chunk in chunks {
            // The writer acknowledgement supplies backpressure; no fixed per-chunk sleep.
            write_via_writer_tx(&writer_tx, chunk.to_vec())?;
        }
        Ok(())
    }

    /// 会话的输入互斥锁（按需创建）。
    pub fn input_lock(&self, session_id: &str) -> Result<Arc<Mutex<()>>> {
        let mut mutexes = self
            .input_mutexes
            .lock()
            .map_err(|_| anyhow!("terminal input mutexes lock poisoned"))?;
        Ok(mutexes
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone())
    }

    /// 清掉会话的输入锁条目（kill / 自然退出）。锁中毒时什么也不做。
    pub fn remove_input_lock(&self, session_id: &str) {
        if let Ok(mut input_mutexes) = self.input_mutexes.lock() {
            input_mutexes.remove(session_id);
        }
    }

    /// 同上，中毒时照常清理（启动失败回滚路径）。
    pub fn remove_input_lock_recover(&self, session_id: &str) {
        self.input_mutexes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id);
    }

    // ============ 尺寸 ============

    /// 调整终端大小，并同步纯文本缓冲 / 回放尺寸标记 / 待发 geometry。
    pub fn resize(&self, session_id: &str, cols: u16, rows: u16) -> Result<()> {
        let process = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            Arc::clone(
                &sessions
                    .get(session_id)
                    .ok_or_else(|| anyhow!("Session not found: {}", session_id))?
                    .process,
            )
        };
        // A ConPTY resize/recovery may wait. It must not hold every session's lock.
        process.resize(cols, rows)?;
        if let Some(session) = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
        {
            session
                .output_buffer
                .lock()
                .map_err(|_| anyhow!("output buffer lock poisoned"))?
                .resize(cols, rows);
            session
                .replay_buffer
                .lock()
                .map_err(|_| anyhow!("replay_buffer lock poisoned"))?
                .record_geometry(cols, rows);
            session.output_flow.note_geometry(cols, rows);
        }
        Ok(())
    }

    // ============ 退出 / dead_buffers ============

    /// 已从会话表移除的会话转存进 dead_buffers（缩到 dead 上限，保留 5 分钟供事后读取）。
    ///
    /// 可以在持有 [`Self::lock_sessions`] guard 时调用（只锁会话内部缓冲与 dead_buffers）。
    pub fn bury(&self, session_id: &str, session: &HostSession, pid: u32) {
        // 会话退出后仍保留足够输出供用户回看，5 分钟后清理。
        if let Ok(mut buf) = session.output_buffer.lock() {
            buf.shrink(DEAD_OUTPUT_MAX_LINES, DEAD_OUTPUT_MAX_BYTES);
        }
        if let Ok(mut replay) = session.replay_buffer.lock() {
            replay.shrink(DEAD_REPLAY_MAX_BYTES);
        }
        if let Ok(mut dead) = self.dead_buffers.lock() {
            dead.insert(
                session_id.to_string(),
                DeadBufferEntry {
                    output_buffer: Arc::clone(&session.output_buffer),
                    replay_buffer: Arc::clone(&session.replay_buffer),
                    subscribers: Arc::clone(&session.subscribers),
                    created_at: Instant::now(),
                    exit_code: Arc::clone(&session.exit_code),
                    pid: Some(pid),
                    last_output_at: epoch_millis(),
                },
            );
        }
        // dead 条目已就位（带同一张订阅表）之后才摘输出句柄，`subscribe` 不会两边都落空。
        // 只摘同一会话的那份（同 id 重新起会话时不误删新的）。
        let mut streams = self
            .output_streams
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if streams
            .get(session_id)
            .is_some_and(|stream| Arc::ptr_eq(&stream.subscribers, &session.subscribers))
        {
            streams.remove(session_id);
        }
    }

    /// 主动清理过期 dead_buffers（>5 分钟），防止内存泄漏。
    ///
    /// 顺带清理从没 bury 过的输出句柄（启动失败回滚、cleanup_all）：读线程关表满 5 分钟
    /// 即丢——同 dead_buffers 的保留口径。
    pub fn prune_dead(&self) {
        if let Ok(mut dead) = self.dead_buffers.lock() {
            dead.retain(|_, entry| entry.is_fresh());
        }
        self.output_streams
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .retain(|_, stream| {
                stream
                    .subscribers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .closed_for()
                    .is_none_or(|elapsed| elapsed.as_secs() < 300)
            });
    }

    /// 已退出会话的最终状态（懒清理过期条目）；不在 dead_buffers 里时为 `None`。
    pub fn dead_session(&self, session_id: &str) -> Result<Option<DeadSessionInfo>> {
        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.is_fresh());
        Ok(dead.get(session_id).map(|entry| DeadSessionInfo {
            pid: entry.pid,
            exit_code: *entry.exit_code.lock().unwrap_or_else(|e| e.into_inner()),
            last_output_at: entry.last_output_at,
        }))
    }

    /// 测试用：直接摆放 / 检查 dead_buffers 条目（下游测试经 `test-util` feature 使用）。
    #[cfg(any(test, feature = "test-util"))]
    pub fn lock_dead_buffers(&self) -> MutexGuard<'_, HashMap<String, DeadBufferEntry>> {
        self.dead_buffers.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ============ 输出读取 ============

    /// 活跃会话与 dead_buffers 的 id 并集。
    pub fn output_session_ids(&self) -> HashSet<String> {
        let mut ids: HashSet<String> = self
            .sessions
            .lock()
            .map(|sessions| sessions.keys().cloned().collect())
            .unwrap_or_default();
        if let Ok(dead) = self.dead_buffers.lock() {
            ids.extend(dead.keys().cloned());
        }
        ids
    }

    /// 所有活跃会话 + 未过期 dead 会话的纯文本输出（空缓冲不列出；活跃优先）。
    pub fn all_output_lines(&self) -> HashMap<String, Vec<String>> {
        let mut result = HashMap::new();

        // 活跃会话
        if let Ok(sessions) = self.sessions.lock() {
            for (id, session) in sessions.iter() {
                if let Ok(buf) = session.output_buffer.lock() {
                    let lines = buf.get_recent(0);
                    if !lines.is_empty() {
                        result.insert(id.clone(), lines);
                    }
                }
            }
        }

        // 已退出但尚未过期的会话
        if let Ok(dead) = self.dead_buffers.lock() {
            for (id, entry) in dead.iter() {
                if !result.contains_key(id) {
                    if let Ok(buf) = entry.output_buffer.lock() {
                        let lines = buf.get_recent(0);
                        if !lines.is_empty() {
                            result.insert(id.clone(), lines);
                        }
                    }
                }
            }
        }
        result
    }

    /// 纯文本缓冲（活跃优先，其次 dead，懒清理过期条目）与「进程是否已退出」。
    pub fn text_buffer(
        &self,
        session_id: &str,
    ) -> Result<Option<(Arc<Mutex<OutputBuffer>>, bool)>> {
        let live = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
            .map(|session| {
                (
                    session.output_buffer.clone(),
                    session
                        .exit_code
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some(),
                )
            });
        if live.is_some() {
            return Ok(live);
        }
        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.is_fresh());
        Ok(dead.get(session_id).map(|entry| {
            (
                entry.output_buffer.clone(),
                entry
                    .exit_code
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some(),
            )
        }))
    }

    /// 活跃会话与 dead_buffers 双查 replay_buffer（懒清理过期条目）。
    fn find_replay_buffer(&self, session_id: &str) -> Result<Option<Arc<Mutex<ReplayBuffer>>>> {
        let replay_arc = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.replay_buffer))
        };
        if replay_arc.is_some() {
            return Ok(replay_arc);
        }
        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.is_fresh());
        Ok(dead
            .get(session_id)
            .map(|entry| Arc::clone(&entry.replay_buffer)))
    }

    /// 原始 VT replay 快照（活跃 + dead）。会话存在但尚无输出时返回空快照；不存在时 `None`。
    pub fn replay_snapshot(&self, session_id: &str) -> Result<Option<TerminalReplaySnapshot>> {
        let Some(replay_arc) = self.find_replay_buffer(session_id)? else {
            return Ok(None);
        };
        let replay = replay_arc
            .lock()
            .map_err(|_| anyhow!("replay_buffer lock poisoned"))?;
        Ok(Some(replay.snapshot()))
    }

    /// 从 `from_seq` 续订输出：起点（增量或「要快照」）+ 之后的实时 chunk（见
    /// `output_subscribe` 模块注释）。纯增量 API，不影响 [`OutputSink`] 路径。
    ///
    /// 读线程还活着（活跃会话，或 kill 摘表后 / bury 后读线程尚未退出）时登记一个有界队列
    /// （[`SUBSCRIPTION_QUEUE_CAPACITY`]），读线程退出时断开；读线程已退出的 dead 会话
    /// 只给起点，`events` 立即断开。会话不存在时 `None`。
    pub fn subscribe(&self, session_id: &str, from_seq: u64) -> Result<Option<Subscription>> {
        self.subscribe_with_capacity(session_id, from_seq, SUBSCRIPTION_QUEUE_CAPACITY)
    }

    pub(super) fn subscribe_with_capacity(
        &self,
        session_id: &str,
        from_seq: u64,
        capacity: usize,
    ) -> Result<Option<Subscription>> {
        let Some(stream) = self.find_output_stream(session_id)? else {
            return Ok(None);
        };
        // 锁顺序 replay → subscribers：与读线程 push + 扇出同一把 replay 锁，
        // 起点与第一个实时 chunk 之间无缝无重。读线程已关表时 `register` 返回已断开的
        // 接收端——不论会话此刻在哪张表里。
        let replay = stream
            .replay_buffer
            .lock()
            .map_err(|_| anyhow!("replay_buffer lock poisoned"))?;
        let start = subscription_start(&replay, from_seq);
        let events = output_subscribe::register(&stream.subscribers, capacity);
        Ok(Some(Subscription { start, events }))
    }

    /// 订阅要用的 replay 与订阅表：输出句柄表 → 活跃会话 → dead_buffers（懒清理过期）。
    ///
    /// 查找顺序配合 kill（先摘 `sessions` 再 `bury`）与 `bury`（先插 dead 再摘句柄）：
    /// 起过读线程的会话在摘表到 bury 之间仍在句柄表里，bury 之后在 dead 里。
    fn find_output_stream(&self, session_id: &str) -> Result<Option<OutputStream>> {
        let streaming = self
            .output_streams
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(session_id)
            .cloned();
        if streaming.is_some() {
            return Ok(streaming);
        }
        // 已登记、读线程还没起（或测试里不起线程的会话）。
        let live = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?
            .get(session_id)
            .map(|session| OutputStream {
                replay_buffer: Arc::clone(&session.replay_buffer),
                subscribers: Arc::clone(&session.subscribers),
            });
        if live.is_some() {
            return Ok(live);
        }
        let mut dead = self
            .dead_buffers
            .lock()
            .map_err(|_| anyhow!("dead_buffers lock poisoned"))?;
        dead.retain(|_, entry| entry.is_fresh());
        Ok(dead.get(session_id).map(|entry| OutputStream {
            replay_buffer: Arc::clone(&entry.replay_buffer),
            subscribers: Arc::clone(&entry.subscribers),
        }))
    }

    /// checkpoint+delta 结构化恢复快照（活跃 + dead）。会话不存在时 `None`。
    pub fn recovery_snapshot(&self, session_id: &str) -> Result<Option<TerminalRecoverySnapshot>> {
        let Some(replay_arc) = self.find_replay_buffer(session_id)? else {
            return Ok(None);
        };
        let replay = replay_arc
            .lock()
            .map_err(|_| anyhow!("replay_buffer lock poisoned"))?;
        Ok(Some(replay.recovery_snapshot()))
    }

    /// 存储前端上传的画面照片（活跃 + dead）。会话不存在时 `Ok(None)`；
    /// 拒收原因以 `StoreCheckpointOutcome` 结构化返回而非错误。
    pub fn store_checkpoint(
        &self,
        session_id: &str,
        cp: TerminalCheckpoint,
    ) -> Result<Option<StoreCheckpointOutcome>> {
        let Some(replay_arc) = self.find_replay_buffer(session_id)? else {
            return Ok(None);
        };
        let mut replay = replay_arc
            .lock()
            .map_err(|_| anyhow!("replay_buffer lock poisoned"))?;
        Ok(Some(replay.store_checkpoint(cp)))
    }

    /// 需要补拍照片的活跃会话：有效照片的 anchor 与 pushed_seq 差超过 `threshold_bytes`。
    /// **无照片不催**（首拍由前端边沿触发）；dead 会话不催（前端已不在看）。
    pub fn needs_checkpoint(&self, threshold_bytes: u64) -> Vec<String> {
        let replay_arcs: Vec<(String, Arc<Mutex<ReplayBuffer>>)> = match self.sessions.lock() {
            Ok(sessions) => sessions
                .iter()
                .map(|(session_id, session)| {
                    (session_id.clone(), Arc::clone(&session.replay_buffer))
                })
                .collect(),
            Err(_) => return Vec::new(),
        };
        replay_arcs
            .into_iter()
            .filter(|(_, replay_arc)| {
                replay_arc
                    .lock()
                    .map(|replay| replay.needs_checkpoint(threshold_bytes))
                    .unwrap_or(false)
            })
            .map(|(session_id, _)| session_id)
            .collect()
    }

    /// 重算所有活跃会话的 replay 上限。
    ///
    /// 调小会立刻 front-drop 到新上限（`ReplayBuffer::shrink`）；调大只抬上限，
    /// 已经淘汰掉的历史不会回来。
    pub fn set_replay_max_bytes(&self, max_bytes: usize) -> Result<()> {
        let buffers: Vec<Arc<Mutex<ReplayBuffer>>> = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .values()
                .map(|session| Arc::clone(&session.replay_buffer))
                .collect()
        };
        // 逐个上锁而不是攥着 sessions 锁做——replay 锁被 reader 线程高频争用，
        // 在这里嵌套持有会把整张会话表卡在洪流的节奏上。
        for buffer in buffers {
            if let Ok(mut replay) = buffer.lock() {
                replay.shrink(max_bytes);
            }
        }
        Ok(())
    }

    // ============ 流控 ============

    /// 记录前端的输出投递回执（B-5）。未知会话静默忽略。
    pub fn ack(&self, session_id: &str, processed_end_seq: u64) -> Result<()> {
        let flow = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions
                .get(session_id)
                .map(|session| Arc::clone(&session.output_flow))
        };
        if let Some(flow) = flow {
            flow.note_acked(processed_end_seq);
        }
        Ok(())
    }

    /// 只读投递水位快照（含 reader 心跳）。未知会话返回 `None`。
    pub fn flow_diagnostics(&self, session_id: &str) -> Result<Option<OutputFlowDiagnostics>> {
        let snapshot = {
            let sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions.get(session_id).map(|session| {
                (
                    Arc::clone(&session.output_flow),
                    Arc::clone(&session.reader_watch),
                )
            })
        };
        Ok(snapshot.map(|(flow, watch)| {
            let mut diagnostics = flow.diagnostics(session_id);
            diagnostics.last_read_ok_ms_ago = watch.last_ok_ms_ago();
            diagnostics.reader_blocked_ms = watch.blocked_ms();
            diagnostics.conpty_kick_count = watch.recovery_count();
            if let Some((alive, panicked, phase, age)) = watch.lifecycle() {
                diagnostics.reader_alive = Some(alive);
                diagnostics.reader_panicked = panicked;
                diagnostics.reader_phase = Some(phase.to_string());
                diagnostics.reader_phase_age_ms = age;
            }
            diagnostics
        }))
    }

    /// 每会话的投递水位快照。
    pub fn flow_stats(&self) -> Result<Vec<TerminalOutputFlowStat>> {
        let sessions = self
            .sessions
            .lock()
            .map_err(|_| anyhow!("sessions lock poisoned"))?;
        Ok(sessions
            .iter()
            .map(|(session_id, session)| TerminalOutputFlowStat {
                session_id: session_id.clone(),
                sent_seq: session.output_flow.sent_seq(),
                acked_seq: session.output_flow.acked_seq(),
                in_flight_bytes: session.output_flow.in_flight(),
                ever_acked: session.output_flow.ever_acked(),
                ack_silence_ms: session
                    .output_flow
                    .ack_silence()
                    .map(|elapsed| elapsed.as_millis() as u64),
            })
            .collect())
    }
}
