//! 读取线程：读 PTY 输出，解码后写入缓冲、识别状态信号，再交给合批线程。

use super::*;

pub(super) struct OutputReader {
    pub(super) session_id: String,
    pub(super) cli_tool: CliTool,
    pub(super) pid: u32,
    pub(super) reader: Box<dyn Read + Send>,
    pub(super) batch_tx: mpsc::SyncSender<(String, Option<u64>)>,
    pub(super) writer_tx: mpsc::SyncSender<WriterCommand>,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) notifier: Arc<dyn SessionNotifier>,
    pub(super) status: Arc<Mutex<SessionStatus>>,
    pub(super) hook_updated_at: Arc<Mutex<Option<Instant>>>,
    pub(super) last_output_at: Arc<Mutex<Instant>>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) replay_buffer: Arc<Mutex<ReplayBuffer>>,
    pub(super) paste_ready: Arc<AtomicBool>,
    pub(super) output_flow: Arc<OutputFlowGate>,
    pub(super) watch: Arc<ReaderIoWatch>,
    pub(super) ssh_auth_runtime: Option<Arc<Mutex<SshAuthRuntime>>>,
    pub(super) osc_capture: Option<osc_resume_capture::OscResumeCapture>,
    /// OSC 7501 按 PTY 的 CLI 限定来源（任何程序都能吐出这个格式）。
    pub(super) osc7501_scope: osc_state_detect::Osc7501Scope,
    /// 自报终端状态的 CLI 才把一轮的开始 / 结束转给桌面；有 hook 的走 HTTP，不重复报。
    pub(super) osc_reports_turns: bool,
    pub(super) state_machine: Arc<Mutex<Option<Arc<crate::services::SessionStateMachine>>>>,
    pub(super) osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    pub(super) resource_policy_store:
        Arc<parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    pub(super) job_memory_store: Arc<parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    pub(super) status_source_store: StatusSourceStore,
    pub(super) runtime_kind: String,
    pub(super) wsl_distro: Option<String>,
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
            cli_tool,
            pid: reader_pid,
            mut reader,
            batch_tx,
            writer_tx: read_writer_tx,
            emitter: read_emitter,
            notifier: read_notifier,
            status: read_status,
            hook_updated_at: read_hook_updated_at,
            last_output_at: read_last_output,
            cancelled: read_cancelled,
            output_buffer: read_output_buffer,
            replay_buffer: read_replay_buffer,
            paste_ready: read_paste_ready,
            output_flow: read_output_flow,
            watch: read_watch,
            ssh_auth_runtime: read_ssh_auth_runtime,
            mut osc_capture,
            osc7501_scope: read_osc7501_scope,
            osc_reports_turns,
            state_machine: read_machines,
            osc_progress_store: read_osc_store,
            resource_policy_store: read_policy_store,
            job_memory_store: read_memory_store,
            status_source_store: read_source_store,
            runtime_kind: read_runtime_kind,
            wsl_distro: read_wsl_distro,
            #[cfg(windows)]
            disable_sanitize,
        } = self;
        // 每会话只警告一次：队列满往往是连续的，逐 chunk 打日志会把日志刷爆。
        let read_desync_warned = AtomicBool::new(false);
        let osc_fallback = std::sync::LazyLock::new({
            let (status, hook_at, notifier) = (
                read_status.clone(),
                read_hook_updated_at.clone(),
                read_notifier.clone(),
            );
            move || osc_fallback_state_machine(status, hook_at, notifier, osc_reports_turns)
        });
        let _reader_scope = read_watch.reader_scope();
        let mut buf = [0u8; 4096];
        let prev_status = Mutex::new(SessionStatus::Active);
        // 连续确认计数（issue #61）：Codex 强判据需连续 2 个 chunk 复现，
        // 单个 chunk 或弱提示不改变状态，也不触发 WaitingInput 通知。
        let mut codex_waiting_strong_streak = 0u8;
        let mut idle_output_streak = IdleOutputStreak::default();
        let mut unsolicited_output_streak = IdleOutputStreak::default();
        let mut utf8_carry: Vec<u8> = Vec::new();
        let mut first_output = true;
        let mut last_emitted_status = SessionStatus::Active;
        let mut last_status_emit_time = Instant::now();
        // busy-loop 检测：每秒 read 次数超过阈值则警告
        let mut read_count: u64 = 0;
        let mut read_window_start = Instant::now();
        #[cfg(windows)]
        let mut sanitize_state = WindowsOutputSanitizeState::default();
        let mut osc_detector =
            osc_state_detect::OscStateDetector::new().with_osc7501_scope(read_osc7501_scope);
        let mut csi_mode_detector = csi_mode_detect::CsiModeDetector::new();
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
                let _ =
                    read_emitter.emit(EV::TERMINAL_DESYNC, serde_json::json!({ "sessionId": sid }));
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

                    read_watch.processing("terminal-modes");
                    csi_mode_detector.process(data.as_bytes(), |signal| match signal {
                        csi_mode_detect::CsiModeSignal::PasteReady(ready) => {
                            read_paste_ready.store(ready, Ordering::Release);
                        }
                        csi_mode_detect::CsiModeSignal::AlternateBufferExited => {
                            read_paste_ready.store(false, Ordering::Release);
                        }
                    });

                    // OSC 状态信号（in-band 通道）：hook 的 terminalSequence 标记、
                    // shell 集成的 133 命令边界、OSC 9 通知、OSC 9;4 进度。
                    // 状态类信号汇入状态机（与 HTTP hook 通道在
                    // on_event_with_channel 内跨通道去重）；Progress 走独立
                    // 旁路存储，**不进状态机**（F5.1），所以处理不被 sm 门控——
                    // OSC-only CLI（无 hook）也要能显示进度徽章。
                    // A PTY can outlive many daemon host terms. Never retain a previous
                    // term's listener set in the reader or waiter.
                    let read_state_machine =
                        read_machines.lock().ok().and_then(|slot| slot.clone());
                    osc_detector.process(data.as_bytes(), |signal| {
                        apply_osc_progress_signal(&read_osc_store, &sid, &signal);
                        apply_osc_signal(
                            read_state_machine.as_ref().unwrap_or_else(|| &osc_fallback),
                            &sid,
                            signal,
                        );
                        // CLI 自报的状态信号与 HTTP hook 同样权威
                        note_status_source(&read_source_store, &sid, StatusSource::Hook);
                    });

                    read_watch.processing("status-inference");
                    // 更新状态（先记下距上一段输出的间隔，供无人触发输出的判定用）
                    let since_prev_output = {
                        let mut ts = read_last_output.lock().unwrap_or_else(|e| {
                            warn!("last_output_at lock poisoned, using fallback value");
                            e.into_inner()
                        });
                        let now = Instant::now();
                        let since = now.saturating_duration_since(*ts);
                        *ts = now;
                        since
                    };

                    // 推断状态
                    let (raw_inferred, strong_waiting) = infer_status_with_strength(&data);
                    let raw_strong_waiting =
                        raw_inferred == SessionStatus::WaitingInput && strong_waiting;
                    let inferred = stabilize_codex_waiting_status(
                        cli_tool,
                        raw_inferred,
                        raw_strong_waiting,
                        &mut codex_waiting_strong_streak,
                    );
                    let inferred = gate_unsolicited_busy(
                        *read_status.lock().unwrap_or_else(|e| e.into_inner()),
                        inferred,
                        since_prev_output,
                        read_output_flow.input_within(UNSOLICITED_INPUT_WINDOW),
                        &mut unsolicited_output_streak,
                        Instant::now(),
                    );
                    // 阶段 2.8：hook 在 30s 内活跃时，ANSI 推断仅作"无变更"兜底，
                    // 不覆盖 SessionStateMachine 维护的细分 status（Thinking / ToolRunning /
                    // Compacting / WaitingInput / Error / Idle）。
                    let hook_active = read_state_machine
                        .as_ref()
                        .and_then(|sm| sm.seconds_since_last_hook(&sid))
                        .map(|secs| secs < 30)
                        .unwrap_or(false);
                    if release_hook_idle_on_sustained_output(
                        &read_status,
                        &read_hook_updated_at,
                        &mut idle_output_streak,
                        Instant::now(),
                    ) {
                        debug!(session_id = %sid, "hook idle guard released by sustained output");
                    }
                    let (new_status, hook_active) = update_pty_status(
                        &read_status,
                        &read_hook_updated_at,
                        hook_active,
                        inferred,
                        Instant::now(),
                    );
                    if !hook_active {
                        // 走了画面推断兜底：按判据强弱记来源（弱等待只该改徽章，不该拉人）
                        let source =
                            if new_status == SessionStatus::WaitingInput && !raw_strong_waiting {
                                StatusSource::PtyWeak
                            } else {
                                StatusSource::Pty
                            };
                        note_status_source(&read_source_store, &sid, source);
                    }

                    // 检测状态变更并触发通知
                    // 阶段 2.8：hook 主导时不再由 PTY 触发 WaitingInput 通知（hook 自己上报更准）。
                    // 弱判据（`?` 结尾/裸 `>`/shell 提示符）只改徽章不弹通知：grok 这类
                    // TUI 底栏常驻 `>`，每次重绘都翻出一次伪边沿，曾造成 1-2 分钟一张的
                    // 「需要你输入」通知洪水。
                    // Codex 的连续确认已在写入状态前完成；因此通知看到的 WaitingInput
                    // 一定来自稳定强提示，而不是单个 TUI 重绘 chunk。
                    let strong_waiting =
                        new_status == SessionStatus::WaitingInput && raw_strong_waiting;
                    if !hook_active {
                        let mut prev = prev_status.lock().unwrap_or_else(|e| {
                            warn!("prev_status lock poisoned, using fallback value");
                            e.into_inner()
                        });
                        if *prev != SessionStatus::WaitingInput
                            && new_status == SessionStatus::WaitingInput
                            && strong_waiting
                        {
                            read_notifier.notify_waiting_input(&sid);
                        }
                        *prev = new_status;
                    }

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
                    // Only SSH authentication needs this additional text view.
                    let normalized_prompt = read_ssh_auth_runtime
                        .as_ref()
                        .map(|_| normalize_prompt_text(&data));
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
                            let _ = read_emitter
                                .emit(EV::TERMINAL_DESYNC, serde_json::json!({ "sessionId": sid }));
                        }
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                            warn!(session_id = %sid, "[pty-read] batcher disconnected; reader stopping");
                            break;
                        }
                    }

                    if let (Some(runtime), Some(normalized_prompt)) =
                        (read_ssh_auth_runtime.as_ref(), normalized_prompt)
                    {
                        if let Ok(mut runtime) = runtime.lock() {
                            runtime.prompt_buffer.push_str(&normalized_prompt);
                            if runtime.prompt_buffer.len() > 512 {
                                // keep_from 是字节偏移；SSH MOTD/中文 banner 含多字节
                                // 字符时可能落在字符中间，drain 非字符边界会 panic
                                // 并毒化本锁。向后对齐到最近的字符边界（最多多丢 3B）。
                                let mut keep_from = runtime.prompt_buffer.len() - 512;
                                while keep_from < runtime.prompt_buffer.len()
                                    && !runtime.prompt_buffer.is_char_boundary(keep_from)
                                {
                                    keep_from += 1;
                                }
                                runtime.prompt_buffer.drain(..keep_from);
                            }
                            let last_line = runtime
                                .prompt_buffer
                                .rsplit('\n')
                                .next()
                                .map(|line| line.trim_end().to_string());
                            if let Some(last_line) = last_line {
                                if !runtime.auto_response_sent
                                    && looks_like_ssh_password_prompt(&last_line)
                                {
                                    let password = ssh_password_response(&runtime.saved_password);
                                    if write_via_writer_tx(&read_writer_tx, password).is_ok() {
                                        runtime.auto_response_sent = true;
                                        runtime.prompt_buffer.clear();
                                    }
                                }
                            }
                        }
                    }

                    read_watch.processing("status-emit");
                    // 发送状态事件（节流：仅在 status 变化或距上次发射 ≥2s 时发射）
                    let now_instant = Instant::now();
                    let status_changed = new_status != last_emitted_status;
                    let time_elapsed = now_instant.duration_since(last_status_emit_time)
                        >= std::time::Duration::from_secs(2);

                    if status_changed || time_elapsed {
                        let status_for_emit = new_status;
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let now_ms = current_epoch_millis();
                            let _ = read_emitter.emit(
                                EV::TERMINAL_STATUS,
                                serde_json::to_value(build_session_status_info(
                                    sid.clone(),
                                    status_for_emit,
                                    now_ms,
                                    Some(reader_pid),
                                    None,
                                    read_state_machine.as_ref(),
                                    Some(&read_osc_store),
                                    Some(&read_policy_store),
                                    Some(&read_memory_store),
                                    Some(read_runtime_kind.as_str()),
                                    read_wsl_distro.as_deref(),
                                    Some(&read_source_store),
                                ))
                                .unwrap_or_default(),
                            );
                        }));
                        last_emitted_status = new_status;
                        last_status_emit_time = now_instant;
                    }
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
