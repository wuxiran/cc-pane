//! 向终端写入：写线程、粘贴与提交、用户输入记录。

use super::*;

pub(super) enum WriterCommand {
    Write {
        data: Vec<u8>,
        ack: mpsc::Sender<Result<(), String>>,
    },
}

pub(super) const TERMINAL_WRITE_CHUNK_SIZE: usize = 16 * 1024;

pub(super) const TERMINAL_WRITE_ACK_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) const SUBMIT_TEXT_MAX_BYTES: usize = 256 * 1024;

pub(super) const BRACKETED_PASTE_START: &str = "\x1b[200~";

pub(super) const BRACKETED_PASTE_END: &str = "\x1b[201~";

pub(super) const PASTE_READY_SUBMIT_DELAY_MS: u64 = 200;

/// 把文本包进终端 bracketed-paste 协议，并移除所有内嵌结束标记。
///
/// 在完整字符串上清洗后才进入分块写入，因此结束标记即使原输入跨调用方分片拼接，
/// 也无法提前逃逸粘贴块。
pub fn wrap_bracketed_paste(text: &str) -> String {
    let sanitized = text.replace(BRACKETED_PASTE_END, "");
    let mut wrapped = String::with_capacity(
        BRACKETED_PASTE_START.len() + sanitized.len() + BRACKETED_PASTE_END.len(),
    );
    wrapped.push_str(BRACKETED_PASTE_START);
    wrapped.push_str(&sanitized);
    wrapped.push_str(BRACKETED_PASTE_END);
    wrapped
}

pub(super) fn is_native_slash_command(text: &str) -> bool {
    let Some(command) = text.strip_prefix('/') else {
        return false;
    };
    let name = command.split(' ').next().unwrap_or_default();
    !name.is_empty()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':'))
        && !text.chars().any(char::is_control)
}

pub(super) fn submit_delay_ms(text_len: usize, paste_ready: bool) -> u64 {
    if paste_ready {
        PASTE_READY_SUBMIT_DELAY_MS
    } else {
        std::cmp::min(200 + (text_len as u64 / 512) * 30, 5000)
    }
}

pub(super) fn summarize_input_bytes(data: &[u8]) -> serde_json::Value {
    serde_json::json!({ "charCount": String::from_utf8_lossy(data).chars().count(), "utf8Bytes": data.len() })
}

pub(super) fn spawn_terminal_writer(
    session_id: String,
    mut writer: Box<dyn Write + Send>,
) -> std::io::Result<mpsc::SyncSender<WriterCommand>> {
    let (writer_tx, writer_rx) = mpsc::sync_channel::<WriterCommand>(64);

    crate::pty::thread::spawn_named("cc-panes-pty-writer", move || {
        let mut logged_first_write = false;
        while let Ok(command) = writer_rx.recv() {
            match command {
                WriterCommand::Write { data, ack } => {
                    // INFO 级首笔写入：「应用里输入无反应」取证的分界点——daemon 收没收
                    // 到 IPC 写入，一条日志即可分辨（debug 级 trace 生产版不可见）。
                    if !logged_first_write {
                        logged_first_write = true;
                        info!(
                            session_id = %session_id,
                            input = %summarize_input_bytes(&data),
                            "terminal-input.info pty.writer.first-write"
                        );
                    }
                    debug!(
                        session_id = %session_id,
                        input = %summarize_input_bytes(&data),
                        "terminal-input.trace pty.writer.write"
                    );
                    let result = writer
                        .write_all(&data)
                        .and_then(|_| writer.flush())
                        .map_err(|error| error.to_string());
                    let should_stop = result.is_err();
                    let _ = ack.send(result);

                    if should_stop {
                        warn!(session_id = %session_id, "Terminal writer stopped after write error");
                        break;
                    }
                }
            }
        }
    })?;

    Ok(writer_tx)
}

pub(super) fn write_via_writer_tx(
    writer_tx: &mpsc::SyncSender<WriterCommand>,
    data: Vec<u8>,
) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }

    let (ack_tx, ack_rx) = mpsc::channel();
    writer_tx
        .try_send(WriterCommand::Write { data, ack: ack_tx })
        .map_err(|error| match error {
            mpsc::TrySendError::Full(_) => anyhow!("Terminal input queue is full"),
            mpsc::TrySendError::Disconnected(_) => anyhow!("Terminal writer is closed"),
        })?;

    match ack_rx.recv_timeout(TERMINAL_WRITE_ACK_TIMEOUT) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(anyhow!(error)),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(anyhow!("Terminal write timed out")),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(anyhow!("Terminal writer stopped")),
    }
}

impl TerminalService {
    /// 目标是否是跑 TUI composer 的 CLI agent（而非纯 shell）。
    ///
    /// 会话查不到时返回 `false`：宁可退回原行为，也不要凭空给未知目标加括号粘贴。
    pub(super) fn session_runs_tui_composer(&self, session_id: &str) -> bool {
        self.session_meta
            .lock()
            .ok()
            .and_then(|session_meta| session_meta.get(session_id).map(|s| s.cli_tool))
            .is_some_and(|cli_tool| cli_tool != CliTool::None)
    }

    pub fn is_paste_ready(&self, session_id: &str) -> AppResult<bool> {
        let session_meta = self
            .session_meta
            .lock()
            .map_err(|_| AppError::from("sessions lock poisoned"))?;
        let meta = session_meta
            .get(session_id)
            .ok_or_else(|| AppError::from(format!("Session not found: {session_id}")))?;
        Ok(meta.paste_ready.load(Ordering::Acquire))
    }

    /// 向终端写入数据（分块写入防止 ConPTY/ink 丢字符）
    ///
    /// 写入由每个 session 独立 writer 线程执行，避免一个假死 SSH 写入
    /// 阻塞全局 sessions 锁并拖住其他窗口。
    /// 写入前端**代答**的终端查询回复（CPR / DA / kitty keyboard / OSC 颜色）。
    ///
    /// 与用户按键的区别只有一条，但很关键：回显开着时，按键**应该**被回显，代答回复
    /// 则必须抑制——它会变成屏幕上的可见垃圾，还会进入 slave 的输入队列，污染下一个
    /// 读 stdin 的程序。所以这条路径先同步查一次 ECHO。
    ///
    /// 抑制条件是**真 cooked**（ECHO 且 ICANON）：那种模式下回复既变成屏幕垃圾、
    /// 程序又读不到（行缓冲在等换行）。只看 ECHO 不够——ECHO 开而 ICANON 关时程序
    /// 确实收得到，那里抑制就是把它正等着的回复吞掉，等于制造永久阻塞。
    ///
    /// 查不到就照写（`cooked_echo_enabled` 返回 `None`）：不拿"不知道"当"是"。
    pub fn write_reply(&self, session_id: &str, data: &str) -> Result<()> {
        if self.tty_cooked_echo(session_id) == Some(true) {
            debug!(
                session_id = %session_id,
                input = %summarize_input_bytes(data.as_bytes()),
                "terminal-input.trace service.write_reply suppressed (tty in cooked echo)"
            );
            return Ok(());
        }
        self.write_serialized(session_id, data, false)
    }

    pub(super) fn tty_cooked_echo(&self, session_id: &str) -> Option<bool> {
        let process = self.sessions.lock().ok()?.get(session_id)?.process.clone();
        process.cooked_echo_enabled()
    }

    pub fn write(&self, session_id: &str, data: &str) -> Result<()> {
        self.write_serialized(session_id, data, true)
    }

    pub(super) fn note_user_input(&self, session_id: &str, data: &str) {
        if data.is_empty() || matches!(data, "\x1b[I" | "\x1b[O") {
            return;
        }
        // 宿主（output_flow）与业务（status / hook_updated_at）都要：host → meta 一起拿。
        if let Ok(tables) = self.lock_session_tables() {
            if let Some((host, session)) = tables.get(session_id) {
                host.output_flow.note_input();
                if let Ok(mut status) = session.status.lock() {
                    if *status == SessionStatus::WaitingInput {
                        *status = SessionStatus::Active;
                        status::note_status_source(
                            &self.status_source_store,
                            session_id,
                            status::StatusSource::Pty,
                        );
                        *session
                            .hook_updated_at
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                    } else if *status == SessionStatus::Idle && data.contains(['\r', '\n']) {
                        // 提交输入后释放 hook Idle 的结构化保护（见 update_pty_status）：
                        // 只有部分 hook 的场景（shell 标签里 agent 退出经 OSC 133;D 落 Idle，
                        // 之后用户在 shell 里跑别的命令）不会再有 hook 把它带离 Idle。
                        // 状态本身不改，交给后续输出推断；有 PromptBefore 的 CLI 很快被 hook 接管。
                        // 判「包含」而非「结尾」：前端 terminalInputQueue 会把回车与紧随的
                        // 焦点上报 / 后续字符拼成一次写入（如 `x\r\x1b[O`）。
                        *session
                            .hook_updated_at
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                    }
                }
            }
        }
    }

    pub(super) fn write_serialized(
        &self,
        session_id: &str,
        data: &str,
        user_input: bool,
    ) -> Result<()> {
        let mutex = self
            .input_mutex_for_session(session_id)
            .map_err(|error| anyhow!(error.to_string()))?;
        let _guard = mutex
            .lock()
            .map_err(|_| anyhow!("terminal input lock poisoned"))?;
        if user_input {
            self.note_user_input(session_id, data);
        }
        self.write_unlocked(session_id, data)
    }

    pub(super) fn write_unlocked(&self, session_id: &str, data: &str) -> Result<()> {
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

    pub(super) fn input_mutex_for_session(&self, session_id: &str) -> AppResult<Arc<Mutex<()>>> {
        let mut mutexes = self
            .input_mutexes
            .lock()
            .map_err(|_| AppError::from("terminal input mutexes lock poisoned"))?;
        Ok(mutexes
            .entry(session_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone())
    }

    /// 原子提交一条用户消息：终端声明支持时使用 bracketed paste，否则发送原始文本；
    /// 持有输入锁等待适配延迟后，再单独发送 Enter。
    pub fn submit_text_to_session(&self, session_id: &str, text: &str) -> AppResult<()> {
        if text.len() > SUBMIT_TEXT_MAX_BYTES {
            // fix(H1) review: submit 文本后端限制 256KB。
            return Err(AppError::from(format!(
                "submit_to_session text must be <= {} bytes",
                SUBMIT_TEXT_MAX_BYTES
            )));
        }

        let paste_ready = self.is_paste_ready(session_id)?;
        // `paste_ready` 的含义只是「我们**观察到**了 DECSET 2004」，观察不到不等于对面
        // 不支持：Windows ConPTY 从不转发这个序列，而 dispatch_task 注入 prompt 常常
        // 发生在 TUI 刚起、还没来得及宣告之前（启动期没有任何等待 paste_ready 的逻辑，
        // 它只在进程退出时被置回 false）。
        //
        // 此时把带换行的多行文本原样写下去，每个 `\n` 到 TUI 就是一次 Enter——消息被
        // 拆成几条是轻的，**composer 里停着的用户草稿会被第一个换行直接提交出去**。
        // `submit_delay_ms` 在这条路径上只是等更久，解决的是时序，解决不了语义。
        //
        // 故判据不看「有没有观察到」，而看**目标是不是带 composer 的 TUI**：是且文本
        // 跨行，就照样包括号粘贴。纯 shell 不适用——它本就该逐行执行，包上反而会让它
        // 把 `[200~` 当字面输入。万一某个 TUI 确实不支持，最坏是屏幕上多出字面标记，
        // 比丢掉用户草稿轻得多。
        let needs_paste_guard =
            !paste_ready && text.contains('\n') && self.session_runs_tui_composer(session_id);
        let slash_command = is_native_slash_command(text);
        let wrapped_text = (!slash_command && (paste_ready || needs_paste_guard))
            .then(|| wrap_bracketed_paste(text));
        let submitted_text = wrapped_text.as_deref().unwrap_or(text);
        if needs_paste_guard {
            debug!(
                session_id = %session_id,
                "terminal-input.trace submit wrapped without observed DECSET 2004 (multiline to TUI)"
            );
        }
        let mutex = self.input_mutex_for_session(session_id)?;
        let _guard = mutex
            .lock()
            .map_err(|_| AppError::from("terminal input lock poisoned"))?;

        // fix(C2) review: 持有 per-session 锁覆盖“写文本 + sleep + 写 Enter”的完整序列。
        self.note_user_input(session_id, submitted_text);
        self.write_unlocked(session_id, submitted_text)
            .map_err(AppError::from)?;
        let delay_ms = submit_delay_ms(text.len(), paste_ready);
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        self.note_user_input(session_id, "\r");
        self.write_unlocked(session_id, "\r")
            .map_err(AppError::from)?;
        Ok(())
    }
}
