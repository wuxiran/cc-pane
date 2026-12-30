//! 测试专用的会话构造器（`HostSession` + `SessionMeta`）。
//!
//! 测试里不要直接写 `HostSession { … }` / `SessionMeta { … }` 字面量：所有假会话都经由
//! 这里成对装进 `TerminalService.sessions` 与 `TerminalService.session_meta`，
//! 与生产路径一样走 `SessionTablesGuard`（host → meta 锁顺序）。
//!
//! 测试读字段时只锁需要的那一张表（宿主字段 `sessions`，业务字段 `session_meta`）；
//! 移除会话用 [`remove_session`]，保证两张表成对变化。

use super::*;

/// `echo` = 「真 cooked（ECHO && ICANON）」。`None` 表示无从判断——非 Unix /
/// SSH 通道就是这种，
/// 抑制逻辑此时必须放行，不能拿"不知道"当"回显开着"。
#[derive(Default)]
pub(super) struct FakePtyProcess {
    pub(super) echo: Option<bool>,
    pub(super) kill_fails: bool,
}

impl PtyProcess for FakePtyProcess {
    fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
        Ok(())
    }

    fn pid(&self) -> u32 {
        1
    }

    fn wait(&self) -> Result<std::process::ExitStatus> {
        Err(anyhow!("fake process does not wait"))
    }

    fn kill(&self) -> Result<()> {
        if self.kill_fails {
            return Err(anyhow!("kill refused"));
        }
        Ok(())
    }

    fn cooked_echo_enabled(&self) -> Option<bool> {
        self.echo
    }
}

/// 把写进 PTY 的每一段字节记成字符串，供断言检查实际发出的输入。
pub(super) struct RecordingWriter {
    pub(super) writes: Arc<Mutex<Vec<String>>>,
}

impl Write for RecordingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(String::from_utf8_lossy(buf).to_string());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// 假会话构造器。默认值即历史上 `install_recording_session` 的那套：
/// 本地 `/repo`、`CliTool::None`、Idle、`FakePtyProcess::default()`。
pub(super) struct TestSession {
    writes: Arc<Mutex<Vec<String>>>,
    launch_id: Option<String>,
    cli_tool: CliTool,
    process: Arc<dyn PtyProcess>,
    managed_pi_state_cleanup: Option<PiManagedStateCleanup>,
}

impl TestSession {
    /// 写入会被记进 `writes` 的会话。
    pub(super) fn recording(writes: Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            writes,
            launch_id: None,
            cli_tool: CliTool::None,
            process: Arc::new(FakePtyProcess::default()),
            managed_pi_state_cleanup: None,
        }
    }

    pub(super) fn launch_id(mut self, launch_id: Option<&str>) -> Self {
        self.launch_id = launch_id.map(str::to_string);
        self
    }

    /// 决定 submit 时是否把目标当作带 composer 的 TUI。
    pub(super) fn cli_tool(mut self, cli_tool: CliTool) -> Self {
        self.cli_tool = cli_tool;
        self
    }

    /// 只改 `FakePtyProcess` 的回显判定，其余保持默认。
    pub(super) fn pty_echo(self, echo: Option<bool>) -> Self {
        self.process(Arc::new(FakePtyProcess {
            echo,
            ..Default::default()
        }))
    }

    pub(super) fn process(mut self, process: Arc<dyn PtyProcess>) -> Self {
        self.process = process;
        self
    }

    pub(super) fn managed_pi_state_cleanup(
        mut self,
        cleanup: Option<PiManagedStateCleanup>,
    ) -> Self {
        self.managed_pi_state_cleanup = cleanup;
        self
    }

    /// 唯一允许写 `HostSession { … }` / `SessionMeta { … }` 字面量的测试代码。
    pub(super) fn build(self, session_id: &str) -> (HostSession, SessionMeta) {
        let writer_tx = spawn_terminal_writer(
            session_id.to_string(),
            Box::new(RecordingWriter {
                writes: self.writes,
            }),
        )
        .unwrap();
        let host = HostSession {
            process: self.process,
            writer_tx,
            exit_code: Arc::new(Mutex::new(None)),
            last_output_at: Arc::new(Mutex::new(Instant::now())),
            cancelled: Arc::new(AtomicBool::new(false)),
            output_buffer: Arc::new(Mutex::new(OutputBuffer::new(10, 1024))),
            replay_buffer: Arc::new(Mutex::new(ReplayBuffer::new_for_test(1024))),
            output_flow: Arc::new(OutputFlowGate::new()),
            reader_watch: Arc::new(ReaderIoWatch::new()),
            subscribers: Arc::default(),
        };
        let meta = SessionMeta {
            launch_id: self.launch_id,
            project_path: "/repo".to_string(),
            runtime_kind: "local".to_string(),
            wsl_distro: None,
            launch_env: None,
            cli_tool: self.cli_tool,
            status: Arc::new(Mutex::new(SessionStatus::Idle)),
            hook_updated_at: Arc::new(Mutex::new(None)),
            paste_ready: Arc::new(AtomicBool::new(false)),
            managed_pi_state_cleanup: self.managed_pi_state_cleanup,
            managed_wsl_pi_state_cleanup: None,
        };
        (host, meta)
    }

    /// 构造并成对登记到 `service.host` 的会话表 + `service.session_meta`（同 id 会覆盖旧会话）。
    pub(super) fn install(self, service: &TerminalService, session_id: &str) {
        let (host, meta) = self.build(session_id);
        service
            .lock_session_tables_recover()
            .insert(session_id, host, meta);
    }
}

/// 成对移除（与生产路径同一入口）。
pub(super) fn remove_session(service: &TerminalService, session_id: &str) {
    service.lock_session_tables_recover().remove(session_id);
}
