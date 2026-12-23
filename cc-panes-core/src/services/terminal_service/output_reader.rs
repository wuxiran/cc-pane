//! 读取线程：读 PTY 输出，解码后写入缓冲、识别状态信号，再交给合批线程。

use super::*;

pub(super) struct OutputReader {
    pub(super) session_id: String,
    pub(super) reader: Box<dyn Read + Send>,
    pub(super) batch_tx: mpsc::SyncSender<(String, Option<u64>)>,
    /// 读线程活着就持有一份写端：写线程（及其 PTY 写句柄）的寿命至少延续到
    /// 读线程退出，与 observer 拆分前一致（不论是否 SSH）。
    pub(super) writer_tx: mpsc::SyncSender<WriterCommand>,
    /// 输出流事件（目前只有 desync）走 sink。
    pub(super) sink: Arc<dyn output_sink::OutputSink>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) replay_buffer: Arc<Mutex<ReplayBuffer>>,
    pub(super) output_flow: Arc<OutputFlowGate>,
    pub(super) watch: Arc<ReaderIoWatch>,
    pub(super) osc_capture: Option<osc_resume_capture::OscResumeCapture>,
    /// 业务 observer，按注册顺序在 OSC 标题捕获之后逐 chunk 调用：
    /// `on_chunk` 在 replay push 之前，`after_send` 在交给合批线程之后。
    pub(super) observers: Vec<Box<dyn output_observer::OutputObserver>>,
    #[cfg(windows)]
    pub(super) disable_sanitize: bool,
}

impl OutputReader {
    pub(super) fn spawn(self) -> Result<std::thread::JoinHandle<()>> {
        crate::pty::thread::spawn_named("cc-panes-pty-reader", move || self.run())
            .map_err(|error| launch_threads::spawn_error("reader", error))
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
            mut osc_capture,
            mut observers,
            #[cfg(windows)]
            disable_sanitize,
        } = self;
        // 每会话只警告一次：队列满往往是连续的，逐 chunk 打日志会把日志刷爆。
        let read_desync_warned = AtomicBool::new(false);
        let _reader_scope = read_watch.reader_scope();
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

                    read_watch.processing("osc-capture");
                    // Codex OSC 标题捕获（done 后仅一次原子读，开销可忽略）
                    if let Some(capture) = osc_capture.as_mut() {
                        capture.scan(&data);
                    }

                    let observer_ctx = output_observer::ObserverCtx::new(&sid, &read_watch);
                    // 终端模式（paste_ready）、OSC 状态信号、状态推断：必须先于 replay push / 发送。
                    output_observer::dispatch_chunk(&mut observers, &observer_ctx, &data);

                    // 追加到原始 VT 回放缓冲区，并取 push 后的 pushed_seq 作为
                    // 本 chunk 的 end seq——seq 必须与 ReplayBuffer 记账同源
                    // （同一字节流同一计数），锁失败时不产 seq（None）。
                    read_watch.processing("replay-buffer");
                    let chunk_end_seq = match read_replay_buffer.lock() {
                        Ok(mut replay) => {
                            replay.push(&data);
                            Some(replay.pushed_seq)
                        }
                        Err(_) => None,
                    };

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
                    output_observer::dispatch_after_send(&mut observers, &observer_ctx);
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
                let chunk_end_seq = match read_replay_buffer.lock() {
                    Ok(mut replay) => {
                        replay.push(&tail);
                        Some(replay.pushed_seq)
                    }
                    Err(_) => None,
                };
                if let Ok(mut buf) = read_output_buffer.lock() {
                    buf.push(&tail);
                }
                let _ = batch_tx.try_send((tail, chunk_end_seq));
            }
        }
        // reader 线程退出时 batch_tx 被 drop，触发 batcher 线程的 Disconnected 分支
    }
}
