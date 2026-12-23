//! 读取线程（宿主）：读 PTY 输出、解码，依次交给业务 observer，再写入缓冲并交给合批线程。

use super::output_decode::{decode_terminal_output, utf8_safe_process};
#[cfg(windows)]
use super::output_decode::{sanitize_windows_output, WindowsOutputSanitizeState};
use super::output_flow::{
    OutputFlowGate, ParkOutcome, FAILSAFE_TIMEOUTS_BEFORE_DESYNC, PRODUCER_PAUSE_FAILSAFE,
};
use super::output_observer;
use super::output_sink::OutputSink;
use super::output_subscribe::OutputSubscribers;
use super::plain_output::OutputBuffer;
use super::replay::ReplayBuffer;
use super::writer::WriterCommand;
use cc_pty::ReaderIoWatch;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;
use tracing::{info, warn};

/// PTY reader → 合批线程的有界通道容量（B-1）。与 WS 层对齐
/// （`ws_emitter.rs` SESSION_CHANNEL_CAPACITY = 256）。生产者暂停是主机制，
/// 这里只在闸门被关掉 / 对端无回执能力 / 洪流快过闸门时兜底。
pub const OUTPUT_BATCH_CHANNEL_CAPACITY: usize = 256;

pub struct OutputReader {
    pub session_id: String,
    pub reader: Box<dyn Read + Send>,
    pub batch_tx: mpsc::SyncSender<(String, Option<u64>)>,
    /// 读线程活着就持有一份写端：写线程（及其 PTY 写句柄）的寿命至少延续到
    /// 读线程退出，与 observer 拆分前一致（不论是否 SSH）。
    pub writer_tx: mpsc::SyncSender<WriterCommand>,
    /// 输出流事件（目前只有 desync）走 sink。
    pub sink: Arc<dyn OutputSink>,
    pub cancelled: Arc<AtomicBool>,
    pub output_buffer: Arc<Mutex<OutputBuffer>>,
    pub replay_buffer: Arc<Mutex<ReplayBuffer>>,
    pub output_flow: Arc<OutputFlowGate>,
    pub watch: Arc<ReaderIoWatch>,
    /// 按 seq 续订的订阅者（P12）：push 进 replay 的同一把锁内扇出，退出时关闭。
    pub subscribers: Arc<Mutex<OutputSubscribers>>,
    /// 业务 observer，按注册顺序逐 chunk 调用：
    /// `on_chunk` 在 replay push 之前，`after_send` 在交给合批线程之后。
    pub observers: Vec<Box<dyn output_observer::OutputObserver>>,
    #[cfg(windows)]
    pub disable_sanitize: bool,
}

impl OutputReader {
    pub fn spawn(self) -> std::io::Result<std::thread::JoinHandle<()>> {
        cc_pty::thread::spawn_named("cc-panes-pty-reader", move || self.run())
    }

    fn run(self) {
        let Self {
            session_id: sid,
            mut reader,
            batch_tx,
            writer_tx: _writer_keepalive,
            sink: read_sink,
            cancelled: read_cancelled,
            output_buffer: read_output_buffer,
            replay_buffer: read_replay_buffer,
            output_flow: read_output_flow,
            watch: read_watch,
            subscribers: read_subscribers,
            observers,
            #[cfg(windows)]
            disable_sanitize,
        } = self;
        // 每次回调都隔离 panic：panic 的 observer 被禁用，读线程继续（P11）。
        let mut observers = output_observer::ObserverSet::new(observers);
        // 每会话只警告一次：队列满往往是连续的，逐 chunk 打日志会把日志刷爆。
        let read_desync_warned = AtomicBool::new(false);
        let _reader_scope = read_watch.reader_scope();
        // 读线程不论怎么退出（EOF / 取消 / 读错 / panic）都断开订阅，消费方不会空等。
        let _close_subscribers = CloseSubscribersOnExit(read_subscribers.clone());
        let mut buf = [0u8; 4096];
        let mut utf8_carry: Vec<u8> = Vec::new();
        let mut first_output = true;
        // busy-loop 检测：每秒 read 次数超过阈值则警告
        let mut read_count: u64 = 0;
        let mut read_window_start = Instant::now();
        #[cfg(windows)]
        let mut sanitize_state = WindowsOutputSanitizeState::default();
        loop {
            if read_cancelled.load(Ordering::Relaxed) {
                break;
            }
            read_watch.processing("flow-control");
            // 生产者暂停（B-1）：水位超标时停在这里不调 read()，PTY 内核缓冲
            // 填满后刷屏的子进程阻塞在自己的 write() 上——被自己的输出限速。
            // 内部保证不会永久卡：ACK 排空、失效超时、cancelled 三条都能放行。
            // SSH 会话拿到的是 disabled gate，这里直接穿过（见 OutputFlowGate 模块注释）。
            if read_output_flow.park_if_paused(&read_cancelled) == ParkOutcome::Stalled {
                // 连续多轮失效超时 = 回执链路已死（前端崩了 / 消息丢了 /
                // WebView 卡死）。只靠失效超时会退化成"每 5 秒放一小口"的
                // 龟速终端；发 desync 让前端丢弃画面从快照重建，链路顺带复位。
                warn!(
                    "[pty-read] session={} delivery stalled ({}s without acks); \
                     signalling desync so the pane rebuilds from snapshot",
                    sid,
                    PRODUCER_PAUSE_FAILSAFE.as_secs() * FAILSAFE_TIMEOUTS_BEFORE_DESYNC
                );
                read_sink.desync(&sid);
            }
            if read_cancelled.load(Ordering::Relaxed) {
                break;
            }
            read_watch.mark_attempt();
            let read_result = reader.read(&mut buf);
            read_watch.mark_returned(matches!(&read_result, Ok(n) if *n > 0));
            match read_result {
                Ok(0) => {
                    warn!(
                        "[pty-read] session={} read returned Ok(0), breaking loop \
                         (read_count={} in {}ms)",
                        sid,
                        read_count,
                        read_window_start.elapsed().as_millis()
                    );
                    break;
                }
                Ok(n) => {
                    // busy-loop 检测
                    read_count += 1;
                    if read_count.is_multiple_of(500) {
                        let elapsed = read_window_start.elapsed();
                        if elapsed.as_secs() < 2 {
                            warn!(
                                "[pty-read] session={} potential busy-loop: {} reads in {}ms \
                                 (last chunk={} bytes)",
                                sid,
                                read_count,
                                elapsed.as_millis(),
                                n
                            );
                        }
                        // 重置窗口
                        read_count = 0;
                        read_window_start = Instant::now();
                    }

                    // 首次输出诊断日志（含 hex），用于排查前端事件注册竞态
                    if first_output {
                        let hex: String = buf[..n]
                            .iter()
                            .map(|b| format!("{:02x}", b))
                            .collect::<Vec<_>>()
                            .join(" ");
                        info!(
                            "[pty-read] session={} first output: {} bytes, hex=[{}]",
                            sid, n, hex
                        );
                        first_output = false;
                    }
                    #[cfg(windows)]
                    let output_bytes =
                        &sanitize_windows_output(&buf[..n], &mut sanitize_state, disable_sanitize);
                    #[cfg(not(windows))]
                    let output_bytes = &buf[..n];

                    if output_bytes.is_empty() {
                        continue;
                    }

                    // UTF-8 安全处理
                    let data = match utf8_safe_process(output_bytes, &mut utf8_carry) {
                        Some(s) => s,
                        None => continue,
                    };

                    // 再次检查取消标志，避免 emit 已死 session 的事件
                    if read_cancelled.load(Ordering::Relaxed) {
                        break;
                    }

                    let observer_ctx = output_observer::ObserverCtx::new(&sid, &read_watch);
                    // 会话 id 标题捕获、终端模式（paste_ready）、OSC 状态信号、状态推断：
                    // 必须先于 replay push / 发送。
                    observers.dispatch_chunk(&observer_ctx, &data);

                    // 追加到原始 VT 回放缓冲区，并取 push 后的 pushed_seq 作为
                    // 本 chunk 的 end seq——seq 必须与 ReplayBuffer 记账同源
                    // （同一字节流同一计数），锁失败时不产 seq（None）。
                    read_watch.processing("replay-buffer");
                    let chunk_end_seq = push_replay(&read_replay_buffer, &read_subscribers, &data);

                    read_watch.processing("text-buffer");
                    // 追加到纯文本输出缓冲区
                    if let Ok(mut buf) = read_output_buffer.lock() {
                        buf.push(&data);
                    }

                    // 发送到批量合并线程（替代直接 emit，降低 IPC 频率）。
                    //
                    // try_send 而非 send：阻塞在这里的 reader 看不到 cancelled
                    // （循环顶部才检查），kill 会话会挂起。队列满时**整段丢弃
                    // 并发 desync**——绝不掐断 VT 序列中段（同 ws_emitter 契约）。
                    // 字节已进 ReplayBuffer，前端走 snapshot 重放补齐。
                    read_watch.processing("batch-send");
                    match batch_tx.try_send((data, chunk_end_seq)) {
                        Ok(()) => {}
                        Err(std::sync::mpsc::TrySendError::Full(_)) => {
                            if !read_desync_warned.swap(true, Ordering::Relaxed) {
                                warn!(
                                    "[pty-read] session={} output batch channel full; \
                                     skipping chunk and signalling desync (capacity={})",
                                    sid, OUTPUT_BATCH_CHANNEL_CAPACITY
                                );
                            }
                            read_sink.desync(&sid);
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                            warn!(session_id = %sid, "[pty-read] batcher disconnected; reader stopping");
                            break;
                        }
                    }

                    // SSH 自动应答、节流状态事件：输出交出去之后再做。
                    observers.dispatch_after_send(&observer_ctx);
                }
                Err(e) => {
                    warn!(
                        "[pty-read] session={} read error: {} (read_count={} in {}ms)",
                        sid,
                        e,
                        read_count,
                        read_window_start.elapsed().as_millis()
                    );
                    break;
                }
            }
        }
        // 收尾 flush：sanitize/utf8 两级 carry 可能还扣着最后一次 read 切断的
        // 序列尾（会话末尾 / read 瞬断）。不 flush 会在 ReplayBuffer 与实时流
        // 里留字节空洞——跨重启交接后洞后的续段丢头，前端 ground 态当正文打印。
        let mut carry_tail: Vec<u8> = Vec::new();
        #[cfg(windows)]
        carry_tail.extend_from_slice(&sanitize_state.carry);
        carry_tail.extend_from_slice(&utf8_carry);
        if !carry_tail.is_empty() {
            let tail = decode_terminal_output(&carry_tail);
            if !tail.is_empty() {
                let chunk_end_seq = push_replay(&read_replay_buffer, &read_subscribers, &tail);
                if let Ok(mut buf) = read_output_buffer.lock() {
                    buf.push(&tail);
                }
                let _ = batch_tx.try_send((tail, chunk_end_seq));
            }
        }
        // 订阅在函数返回时由 `_close_subscribers` 断开（carry 尾巴已在上面扇出）。
        // reader 线程退出时 batch_tx 被 drop，触发 batcher 线程的 Disconnected 分支
    }
}

struct CloseSubscribersOnExit(Arc<Mutex<OutputSubscribers>>);

impl Drop for CloseSubscribersOnExit {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .close();
    }
}

/// 把 chunk 追加进 replay 并扇出给订阅者，返回 push 后的 pushed_seq（本 chunk 的 end seq）。
///
/// 扇出在 replay 锁内做：`SessionHost::subscribe` 也在这把锁内算增量并登记，
/// 两边因此无缝无重（见 `output_subscribe` 模块注释）。锁失败时不产 seq（None）——
/// 与原来的 replay 记账口径一致——也不扇出，但给订阅者闩上 desync：流里缺了这段。
pub(super) fn push_replay(
    replay_buffer: &Mutex<ReplayBuffer>,
    subscribers: &Mutex<OutputSubscribers>,
    data: &str,
) -> Option<u64> {
    let Ok(mut replay) = replay_buffer.lock() else {
        subscribers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .mark_desynced();
        return None;
    };
    replay.push(data);
    let end_seq = replay.pushed_seq;
    subscribers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .publish(data, end_seq);
    Some(end_seq)
}
