//! 进程来源 / 流控模式的选择（P10）：本机走 `Local + Park` 且保留 core 的 cwd 闸门；
//! SSH 走 `Prespawned + Disabled`。SSH 分支经注入的假 `spawn_ssh` 跑真实的来源选择、
//! `HostIo::new()` 与会话线程，不连远端。

use super::*;

fn local_config(cwd: PathBuf) -> PtyConfig {
    PtyConfig {
        cols: 80,
        rows: 24,
        cwd,
        command: String::new(),
        args: Vec::new(),
        env: HashMap::new(),
        env_remove: Vec::new(),
        resource_policy: SessionResourcePolicy::default(),
        on_job_memory_notify: None,
    }
}

#[test]
fn local_source_parks_and_keeps_config() {
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let ssh = service.ssh_connection_service();
    let (source, flow) = session_spawn_source(
        &ssh,
        None,
        None,
        local_config(dir.path().to_owned()),
        spawn_ssh_terminal,
    )
    .expect("valid cwd");
    assert_eq!(flow, FlowMode::Park);
    match source {
        SpawnSource::Local(config) => assert_eq!(config.cwd, dir.path()),
        SpawnSource::Prespawned(_) => panic!("local launch must not be prespawned"),
    }
}

#[test]
fn remote_command_without_connection_stays_local() {
    // 与拆分前的 `match (ssh, ssh_remote_command)` 一致：缺连接就是本机。
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let ssh = service.ssh_connection_service();
    let remote = ("true".to_string(), Vec::new());
    let (source, flow) = session_spawn_source(
        &ssh,
        None,
        Some(&remote),
        local_config(dir.path().to_owned()),
        spawn_ssh_terminal,
    )
    .expect("valid cwd");
    assert_eq!(flow, FlowMode::Park);
    assert!(matches!(source, SpawnSource::Local(_)));
}

#[test]
fn local_source_rejects_missing_cwd_with_error_code() {
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let ssh = service.ssh_connection_service();
    let missing = dir.path().join("missing");
    let error =
        match session_spawn_source(&ssh, None, None, local_config(missing), spawn_ssh_terminal) {
            Ok(_) => panic!("missing cwd must fail before the host spawns"),
            Err(error) => error,
        };
    assert!(error.to_string().contains("PATH_NOT_FOUND"));
}

// --- SSH 分支（注入假 spawn_ssh） ---

/// 假 SSH channel 的测试端：`output` 喂 reader（丢掉 = EOF），丢掉 `exit` 让
/// `wait` 返回，`writes` 收 writer 写出的字节。
struct FakeSsh {
    output: mpsc::Sender<Vec<u8>>,
    exit: mpsc::Sender<()>,
    writes: mpsc::Receiver<Vec<u8>>,
}

struct FakeSshProcess {
    exit: Mutex<mpsc::Receiver<()>>,
}

impl PtyProcess for FakeSshProcess {
    fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
        Ok(())
    }
    fn pid(&self) -> u32 {
        4343
    }
    fn wait(&self) -> Result<std::process::ExitStatus> {
        let exit = self.exit.lock().unwrap_or_else(|e| e.into_inner());
        let _ = exit.recv();
        Err(anyhow!("fake ssh channel closed"))
    }
    fn kill(&self) -> Result<()> {
        Ok(())
    }
}

struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pending.is_empty() {
            match self.rx.recv() {
                Ok(bytes) => self.pending = bytes,
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n)
    }
}

struct ChannelWriter(mpsc::Sender<Vec<u8>>);

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.0.send(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn fake_ssh() -> (FakeSsh, crate::pty::PtySpawnResult) {
    let (output, output_rx) = mpsc::channel();
    let (exit, exit_rx) = mpsc::channel();
    let (writes_tx, writes) = mpsc::channel();
    let spawned = crate::pty::PtySpawnResult {
        process: Arc::new(FakeSshProcess {
            exit: Mutex::new(exit_rx),
        }),
        reader: Box::new(ChannelReader {
            rx: output_rx,
            pending: Vec::new(),
        }),
        writer: Box::new(ChannelWriter(writes_tx)),
        policy_outcome: None,
    };
    (
        FakeSsh {
            output,
            exit,
            writes,
        },
        spawned,
    )
}

fn ssh_connection() -> SshConnectionInfo {
    SshConnectionInfo {
        host: "fake.invalid".to_string(),
        port: 22,
        user: Some("user".to_string()),
        remote_path: "/srv/app".to_string(),
        identity_file: None,
        machine_id: None,
        auth_method: None,
    }
}

fn ssh_scope<'a>(
    connection: &'a SshConnectionInfo,
    cwd: &'a str,
    none_profile: &'a Option<LaunchProfile>,
    none_workspace: &'a Option<crate::models::Workspace>,
) -> LaunchScope<'a> {
    LaunchScope {
        launch_id: None,
        project_path: cwd,
        workspace_name: None,
        workspace_path: None,
        launch_cwd: None,
        local_cwd: cwd,
        cli_tool: CliTool::None,
        resume_id: None,
        runtime: LaunchRuntime::Ssh,
        runtime_kind: "ssh",
        launch_trace_started_at: Instant::now(),
        ssh: Some(connection),
        wsl: None,
        resolved_profile: none_profile,
        resolved_workspace: none_workspace,
        workspace_skill_name: None,
    }
}

/// 让闸门满足「本机会 park」的全部条件：有 ACK 历史、in-flight 远超 HIGH。
fn push_past_high_watermark_with_ack_history(gate: &OutputFlowGate) {
    let high = host::output_flow::PRODUCER_FLOW_HIGH_WATERMARK_BYTES;
    gate.note_sent(Some(1));
    gate.note_acked(1);
    gate.note_sent(Some(high * 4));
    assert!(gate.ever_acked());
    assert!(gate.in_flight() > high);
}

/// SSH 成功创建：真实来源选择给出 `Prespawned + Disabled`，宿主原样接管假进程；
/// 由此建出的 `HostIo` 闸门在高水位 + 有 ACK 历史时仍不 park（共享 ssh2 传输
/// 不能停读，见 `session_spawn_source`）。同样条件下本机闸门会 park——对照组
/// 证明这些条件确实足以触发暂停。
#[test]
fn ssh_create_uses_prespawned_source_with_a_gate_that_never_parks() {
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let connection = ssh_connection();
    let cwd = dir.path().to_string_lossy().to_string();
    let (none_profile, none_workspace) = (None, None);
    let scope = ssh_scope(&connection, &cwd, &none_profile, &none_workspace);
    let remote = (
        "claude".to_string(),
        vec![("K".to_string(), "v".to_string())],
    );
    let (_fake, spawned) = fake_ssh();
    let expected_process = Arc::clone(&spawned.process);

    let mut seen = None;
    let (result, flow) = service
        .spawn_session_process_with(
            &scope,
            "ssh-1",
            Some(&remote),
            // SSH 不做本机 cwd 闸门：本机不存在的目录也必须走 SSH 分支。
            PtyConfig {
                cols: 132,
                rows: 43,
                ..local_config(dir.path().join("missing-local-cwd"))
            },
            "claude",
            &cwd,
            |_, config| {
                seen = Some((
                    config.connection.host.clone(),
                    config.remote_command.to_string(),
                    config.secret_env.to_vec(),
                    config.cols,
                    config.rows,
                ));
                Ok(spawned)
            },
        )
        .expect("fake ssh spawn succeeds");

    assert_eq!(flow, FlowMode::Disabled, "SSH 会话必须走 disabled 闸门");
    assert!(Arc::ptr_eq(&result.process, &expected_process));
    assert_eq!(
        seen,
        Some((
            "fake.invalid".to_string(),
            "claude".to_string(),
            vec![("K".to_string(), "v".to_string())],
            132,
            43,
        ))
    );

    let io = service.new_session_io("ssh-1", 132, 43, flow);
    let gate = &io.host.output_flow;
    assert!(!gate.park_enabled());
    push_past_high_watermark_with_ack_history(gate);
    assert!(!gate.is_parked(), "SSH 闸门越过高水位也不得 park");
    assert_eq!(
        gate.park_if_paused(&AtomicBool::new(false)),
        ParkOutcome::NotParked
    );

    // 对照：本机会话在同样条件下会 park。
    let local = service.new_session_io("local-1", 80, 24, FlowMode::Park);
    push_past_high_watermark_with_ack_history(&local.host.output_flow);
    assert!(local.host.output_flow.is_parked());
}

struct EventNameEmitter(Mutex<mpsc::Sender<String>>);

impl EventEmitter for EventNameEmitter {
    fn emit(&self, event: &str, _payload: serde_json::Value) -> anyhow::Result<()> {
        let _ = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(event.to_string());
        Ok(())
    }
}

/// 用户输入互斥锁被占着（例如一次大粘贴正在分块写）时，SSH 密码提示的自动应答
/// 仍然直接经 writer_tx 到达 writer：读线程不能去等这把锁（见 `ssh_auth_observer`）。
///
/// 装配顺序与 `create_session` 相同：spawn → writer 线程 → `new_session_io` →
/// 登记 → `start_session_threads`；reader / writer 是假 SSH channel。
#[test]
fn ssh_password_reply_reaches_writer_while_user_input_lock_is_held() {
    const WAIT: Duration = Duration::from_secs(10);
    let (service, dir) = super::super::tests::terminal_service_for_test();
    let (events_tx, events) = mpsc::channel();
    let emitter: Arc<dyn EventEmitter> = Arc::new(EventNameEmitter(Mutex::new(events_tx)));
    service.set_emitter(Arc::clone(&emitter));
    let connection = ssh_connection();
    let cwd = dir.path().to_string_lossy().to_string();
    let (none_profile, none_workspace) = (None, None);
    let scope = ssh_scope(&connection, &cwd, &none_profile, &none_workspace);
    let remote = ("claude".to_string(), Vec::new());
    let (fake, spawned) = fake_ssh();
    let sid = "ssh-auth-1";

    let (result, flow) = service
        .spawn_session_process_with(
            &scope,
            sid,
            Some(&remote),
            local_config(dir.path().to_owned()),
            "claude",
            &cwd,
            |_, _| Ok(spawned),
        )
        .expect("fake ssh spawn succeeds");
    let process = result.process;
    let writer_tx =
        host::spawn_terminal_writer(sid.to_string(), result.writer).expect("writer thread");
    let io = service.new_session_io(sid, 80, 24, flow);
    service
        .insert_launched_session(
            None,
            sid,
            io.host
                .clone()
                .into_host_session(Arc::clone(&process), writer_tx.clone()),
            SessionMeta {
                launch_id: None,
                project_path: cwd.clone(),
                runtime_kind: "ssh".to_string(),
                wsl_distro: None,
                launch_env: None,
                cli_tool: CliTool::None,
                status: Arc::clone(&io.meta.status),
                hook_updated_at: Arc::clone(&io.meta.hook_updated_at),
                paste_ready: Arc::clone(&io.meta.paste_ready),
                managed_pi_state_cleanup: None,
                managed_wsl_pi_state_cleanup: None,
            },
        )
        .expect("register session");

    let input_lock = service.input_mutex_for_session(sid).expect("input lock");
    let held = input_lock.lock().expect("hold user input lock");

    service
        .start_session_threads(
            &scope,
            SpawnedSession {
                session_id: sid.to_string(),
                emitter,
                host: SpawnedHost {
                    process,
                    reader: result.reader,
                    writer_tx,
                    io: io.host,
                },
                meta: SpawnedMeta {
                    issued_session_id: None,
                    io: io.meta,
                    notifier: Arc::new(crate::events::NoopNotifier),
                    wsl_distro: None,
                    ssh_auth_runtime: Some(Arc::new(Mutex::new(SshAuthRuntime {
                        prompt_buffer: String::new(),
                        saved_password: "hunter2".to_string(),
                        auto_response_sent: false,
                    }))),
                    launch_started_at: std::time::SystemTime::now(),
                    wsl_rollout_cwd: None,
                    login_account_dir: None,
                    resume_diag: None,
                    pi_state_cleanup: None,
                    wsl_pi_state_cleanup: None,
                },
            },
        )
        .expect("start session threads");

    fake.output
        .send(b"user@fake.invalid's password: ".to_vec())
        .unwrap();
    let reply = fake
        .writes
        .recv_timeout(WAIT)
        .expect("password reply must reach the writer while the input lock is held");
    assert_eq!(reply, b"hunter2\r".to_vec());
    drop(held);

    // 收尾：关 channel → reader EOF、wait 返回 → 退出钩子跑完并发 terminal-exit。
    drop(fake.output);
    drop(fake.exit);
    let deadline = Instant::now() + WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(remaining) {
            Ok(event) if event == EV::TERMINAL_EXIT => break,
            Ok(_) => continue,
            Err(_) => panic!("session did not exit"),
        }
    }
}
