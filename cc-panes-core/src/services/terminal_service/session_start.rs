//! 起进程、登记会话、启动会话线程。

use super::*;

/// 会话业务半边与 observer / 退出钩子共享的状态（进入 [`SessionMeta`]）。
#[derive(Clone)]
pub(super) struct MetaIo {
    pub(super) status: Arc<Mutex<SessionStatus>>,
    pub(super) hook_updated_at: Arc<Mutex<Option<Instant>>>,
    /// 与退出线程共享同一个 Arc（退出时清零），不是副本。
    pub(super) paste_ready: Arc<AtomicBool>,
}

/// 会话与它的几个线程共享的状态（宿主半边 [`HostIo`] 定义在 `host`）。
#[derive(Clone)]
pub(super) struct SessionIo {
    pub(super) host: HostIo,
    pub(super) meta: MetaIo,
}

/// 已登记会话的宿主半边：进程、尚未交给读线程的 reader、写入通道。
pub(super) struct SpawnedHost {
    pub(super) process: Arc<dyn PtyProcess>,
    pub(super) reader: Box<dyn Read + Send>,
    pub(super) writer_tx: mpsc::SyncSender<WriterCommand>,
    pub(super) io: HostIo,
}

/// 已登记会话的业务半边：会话 id 捕获、退出取证与托管状态清理所需的上下文。
pub(super) struct SpawnedMeta {
    pub(super) issued_session_id: Option<String>,
    pub(super) io: MetaIo,
    pub(super) notifier: Arc<dyn SessionNotifier>,
    pub(super) wsl_distro: Option<String>,
    pub(super) ssh_auth_runtime: Option<Arc<Mutex<SshAuthRuntime>>>,
    pub(super) launch_started_at: std::time::SystemTime,
    pub(super) wsl_rollout_cwd: Option<String>,
    pub(super) login_account_dir: Option<PathBuf>,
    pub(super) resume_diag: Option<(String, String, String)>,
    pub(super) pi_state_cleanup: Option<PiManagedStateCleanup>,
    pub(super) wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup>,
}

/// 已登记、等待启动读取与退出线程的会话。
pub(super) struct SpawnedSession {
    pub(super) session_id: String,
    /// 输出 sink 与业务事件共用。
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) host: SpawnedHost,
    pub(super) meta: SpawnedMeta,
}

/// 构造读线程 observer 所需的会话共享状态。
pub(super) struct ReaderObserverInputs<'a> {
    pub(super) cli_tool: CliTool,
    pub(super) pid: u32,
    pub(super) emitter: &'a Arc<dyn EventEmitter>,
    pub(super) notifier: &'a Arc<dyn SessionNotifier>,
    pub(super) status: &'a Arc<Mutex<SessionStatus>>,
    pub(super) hook_updated_at: &'a Arc<Mutex<Option<Instant>>>,
    pub(super) last_output_at: &'a Arc<Mutex<Instant>>,
    pub(super) paste_ready: &'a Arc<AtomicBool>,
    pub(super) output_flow: &'a Arc<OutputFlowGate>,
    pub(super) writer_tx: &'a mpsc::SyncSender<WriterCommand>,
    pub(super) ssh_auth_runtime: Option<&'a Arc<Mutex<SshAuthRuntime>>>,
    /// 会话 id 标题捕获（适配器声明 TerminalTitle 时才有）。
    pub(super) osc_capture: Option<osc_resume_capture::OscResumeCapture>,
    pub(super) runtime_kind: &'a str,
    pub(super) wsl_distro: Option<&'a str>,
}

/// 构造退出钩子所需的会话上下文（[`TerminalService::exit_hooks`]）。
struct ExitHookInputs<'s, 'a> {
    scope: &'s LaunchScope<'a>,
    emitter: &'s Arc<dyn EventEmitter>,
    notifier: Arc<dyn SessionNotifier>,
    output_buffer: &'s Arc<Mutex<OutputBuffer>>,
    status: Arc<Mutex<SessionStatus>>,
    paste_ready: Arc<AtomicBool>,
    issued_session_id: Option<String>,
    wsl_distro: Option<String>,
    resume_diag: Option<(String, String, String)>,
    pi_state_cleanup: Option<PiManagedStateCleanup>,
    wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup>,
}

/// CLI 可能把会话记录写在哪些目录下，供会话 id 捕获扫描。
fn rollout_cwds(scope: &LaunchScope<'_>, wsl_rollout_cwd: Option<&str>) -> Vec<String> {
    let LaunchScope {
        local_cwd,
        ssh,
        wsl,
        ..
    } = *scope;
    if let Some(wsl) = wsl {
        let mut paths: Vec<String> = wsl_rollout_cwd.map(str::to_string).into_iter().collect();
        if let Some(workspace_remote_path) = wsl
            .workspace_remote_path
            .as_deref()
            .filter(|path| !path.trim().is_empty())
        {
            paths.push(workspace_remote_path.to_string());
        }
        if !wsl.remote_path.trim().is_empty() && !paths.iter().any(|path| path == &wsl.remote_path)
        {
            paths.push(wsl.remote_path.clone());
        }
        paths
    } else if ssh.is_none() {
        vec![local_cwd.to_string()]
    } else {
        Vec::new()
    }
}

/// 会话进程的来源与流控模式（[`TerminalService::spawn_session_process`] 交给宿主）。
///
/// - SSH：`Prespawned`（ssh2 channel 自己实现了 `PtyProcess`）+ `FlowMode::Disabled`。
///   SSH 会话不参与生产者暂停：同主机多终端共享一个 ssh2 Session，停读一个
///   channel 会阻塞共享传输拖垮其他终端；且 keepalive 只在 read() 的 WouldBlock
///   分支里发（15s），park 超时即掉线。改由有界通道整段丢弃 + desync 兜底。
/// - 本机：`Local` + `FlowMode::Park`。cwd 闸门在这里先做（与 `crate::pty::spawn_pty`
///   同一道校验）：带错误码的 `AppError` 只能在 core 生成，宿主只调 `cc_pty::spawn_pty`。
///
/// `spawn_ssh` 生产恒为 [`spawn_ssh_terminal`]；可注入只是为了让测试不连真远端也能
/// 走完 SSH 分支（来源选择 + 流控模式），锁住「SSH 不 park」的接线。
fn session_spawn_source(
    ssh_connection_service: &SshConnectionService,
    ssh: Option<&SshConnectionInfo>,
    ssh_remote_command: Option<&(String, Vec<(String, String)>)>,
    config: PtyConfig,
    spawn_ssh: impl FnOnce(
        &SshConnectionService,
        SshTerminalConfig<'_>,
    ) -> Result<crate::pty::PtySpawnResult>,
) -> Result<(SpawnSource, FlowMode)> {
    match (ssh, ssh_remote_command) {
        (Some(connection), Some((remote_command, secret_env))) => {
            let spawned = spawn_ssh(
                ssh_connection_service,
                SshTerminalConfig {
                    connection,
                    remote_command,
                    secret_env,
                    cols: config.cols,
                    rows: config.rows,
                },
            )?;
            Ok((SpawnSource::Prespawned(spawned), FlowMode::Disabled))
        }
        _ => {
            crate::utils::validate_spawn_cwd(&config.cwd).map_err(anyhow::Error::new)?;
            Ok((SpawnSource::Local(config), FlowMode::Park))
        }
    }
}

impl TerminalService {
    /// 启动终端进程（经宿主），连同该会话的流控模式一起返回；失败时清理本次会话写下的
    /// MCP 配置。
    pub(super) fn spawn_session_process(
        &self,
        scope: &LaunchScope<'_>,
        session_id: &str,
        ssh_remote_command: Option<&(String, Vec<(String, String)>)>,
        config: PtyConfig,
        command_for_log: &str,
        cwd_for_log: &str,
    ) -> Result<(crate::pty::PtySpawnResult, FlowMode)> {
        self.spawn_session_process_with(
            scope,
            session_id,
            ssh_remote_command,
            config,
            command_for_log,
            cwd_for_log,
            spawn_ssh_terminal,
        )
    }

    /// [`Self::spawn_session_process`] 的本体，SSH 起进程可注入（见 [`session_spawn_source`]）。
    #[allow(clippy::too_many_arguments)]
    fn spawn_session_process_with(
        &self,
        scope: &LaunchScope<'_>,
        session_id: &str,
        ssh_remote_command: Option<&(String, Vec<(String, String)>)>,
        config: PtyConfig,
        command_for_log: &str,
        cwd_for_log: &str,
        spawn_ssh: impl FnOnce(
            &SshConnectionService,
            SshTerminalConfig<'_>,
        ) -> Result<crate::pty::PtySpawnResult>,
    ) -> Result<(crate::pty::PtySpawnResult, FlowMode)> {
        let LaunchScope { ssh, .. } = *scope;
        let launch_claude = scope.cli_tool != CliTool::None;
        let spawn_attempt = session_spawn_source(
            &self.ssh_connection_service,
            ssh,
            ssh_remote_command,
            config,
            spawn_ssh,
        )
        .and_then(|(source, flow)| Ok((self.host.spawn_process(source)?, flow)));
        match spawn_attempt {
            Ok(result) => {
                info!(
                    session_id = %session_id,
                    command = %command_for_log,
                    launch_claude,
                    "create_session: terminal spawned successfully"
                );
                scope.stage(Some(session_id), "launch.pty.spawned", "ok");
                Ok(result)
            }
            Err(e) => {
                scope.stage(Some(session_id), "launch.failed", "pty.spawn");
                error!(
                    session_id = %session_id,
                    command = %command_for_log,
                    cwd = %cwd_for_log,
                    err = %e,
                    "create_session: PTY spawn FAILED"
                );
                wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), session_id);
                Err(e)
            }
        }
    }

    /// Claude 发号成功：广播确定性 resume id（后端监听写 launch_history 并转发前端）。
    pub(super) fn announce_issued_session_id(
        scope: &LaunchScope<'_>,
        emitter: &Arc<dyn EventEmitter>,
        session_id: &str,
        issued: &str,
        effective_wsl_distro: Option<&str>,
    ) {
        let LaunchScope {
            launch_id,
            project_path,
            workspace_path,
            cli_tool,
            runtime_kind,
            ..
        } = *scope;
        let _ = emitter.emit(
            EV::TERMINAL_RESUME_ID_DETECTED,
            serde_json::json!({
                "sessionId": session_id,
                "resumeSessionId": issued,
                "source": "issued",
                "cliTool": cli_tool.as_id(),
                "runtimeKind": runtime_kind,
                "launchId": launch_id,
                "projectPath": project_path,
                "workspacePath": workspace_path,
                "wslDistro": effective_wsl_distro,
            }),
        );
    }

    /// 策略下发结果进状态（docs/45：只 warn 等于静默降级）。SSH 为 None，不写条目。
    /// WSL：Job 管的只是 wsl.exe 壳，真正的配额是 Linux 侧 scope——以它的结果为准。
    pub(super) fn record_launch_policy(
        &self,
        session_id: &str,
        resource_policy: &SessionResourcePolicy,
        spawn_outcome: Option<&PolicyOutcome>,
        wsl_scope_outcome: Option<&PolicyOutcome>,
        wsl_scope_summary: Option<String>,
    ) {
        if let Some(outcome) = wsl_scope_outcome.or(spawn_outcome) {
            let mut status = ResourcePolicyStatus::from_outcome(outcome, resource_policy);
            if matches!(wsl_scope_outcome, Some(PolicyOutcome::Applied)) {
                // scope 真的建起来了：cgroup 读数可用，Applied 也要把限了什么说出来。
                status.wsl_scope = true;
                status.reason = wsl_scope_summary;
            }
            self.resource_policy_store
                .write()
                .insert(session_id.to_string(), status);
        }
    }

    pub(super) fn new_session_io(
        &self,
        session_id: &str,
        cols: u16,
        rows: u16,
        flow: FlowMode,
    ) -> SessionIo {
        let status = Arc::new(Mutex::new(SessionStatus::Active));
        let hook_updated_at = Arc::new(Mutex::new(None));
        // replay 上限跟随用户的 scrollback 设置：把 scrollback 调到 50k 行的用户
        // 不该在 attach/desync 重建时被 8MB 的硬编码窗口白白截史。
        let replay_max_bytes =
            live_replay_max_bytes(self.settings_service.get_settings().terminal.scrollback);
        let host = HostIo::new(session_id, cols, rows, replay_max_bytes, flow);
        let paste_ready = Arc::new(AtomicBool::new(false));
        SessionIo {
            host,
            meta: MetaIo {
                status,
                hook_updated_at,
                paste_ready,
            },
        }
    }

    /// 把会话两半成对放进会话表；启动已被取消时杀掉进程并报错。
    pub(super) fn insert_launched_session(
        &self,
        launch_id: Option<&str>,
        session_id: &str,
        host: HostSession,
        meta: SessionMeta,
    ) -> Result<()> {
        // Cancellation and registration use one lock order so a timeout racing this block
        // either consumes the marker here or observes and kills the inserted session.
        // 顺序：cancelled_launches → sessions → session_meta。两张表在 cancelled_launches
        // 之内一起登记，`cancel_launch`（同样先拿 cancelled_launches，再查 session_meta 的
        // launch_id）要么看到标记被这里消费，要么看到已登记的会话并 kill 它。
        let mut cancelled_launches = self
            .cancelled_launches
            .lock()
            .map_err(|_| anyhow!("cancelled launches lock poisoned"))?;
        if launch_id.is_some_and(|id| cancelled_launches.remove(id).is_some()) {
            drop(cancelled_launches);
            let _ = host.process.kill();
            return Err(anyhow::Error::new(launch_cancelled_error(
                launch_id,
                "launch.session.register",
            )));
        }
        let mut tables = self
            .lock_session_tables()
            .map_err(|_| anyhow!("sessions lock poisoned"))?;
        tables.insert(session_id, host, meta);
        Ok(())
    }

    /// 读线程 observer，顺序即调用顺序（与拆分前内联代码的执行顺序一致）：
    /// 0. 会话 id 标题捕获（OscResumeCapture，可选）
    /// 1. 终端模式 → paste_ready（必须先于 replay push / 发送）
    /// 2. OSC 状态 / 进度信号
    /// 3. SSH 自动应答：`on_chunk` 只做纯函数归一化，`after_send` 才应答
    /// 4. 状态推断（`on_chunk`）+ 节流状态事件（`after_send`）
    ///
    /// `after_send` 里 SSH 应答先于状态事件，所以 SSH 必须排在状态之前。
    pub(super) fn reader_observers(
        &self,
        inputs: ReaderObserverInputs<'_>,
    ) -> Vec<Box<dyn OutputObserver>> {
        let cli_id = inputs.cli_tool.as_id();
        let mut observers: Vec<Box<dyn OutputObserver>> = Vec::new();
        // OSC 与状态两个 observer 共享每 chunk 一次的状态机快照。
        let chunk_state_machine =
            chunk_state_machine::ChunkStateMachine::new(self.state_machine.clone());
        if let Some(capture) = inputs.osc_capture {
            observers.push(Box::new(capture));
        }
        observers.push(Box::new(signal_observers::TerminalModeObserver::new(
            inputs.paste_ready.clone(),
        )));
        observers.push(Box::new(signal_observers::OscStateObserver::new(
            osc_state_detect::Osc7501Scope::for_cli_tool(&self.cli_registry, cli_id),
            chunk_state_machine.clone(),
            signal_observers::OscFallbackInputs {
                status: inputs.status.clone(),
                hook_updated_at: inputs.hook_updated_at.clone(),
                notifier: inputs.notifier.clone(),
                reports_turns: self
                    .cli_registry
                    .get(cli_id)
                    .is_some_and(|adapter| adapter.terminal_state().is_some()),
            },
            Arc::clone(&self.osc_progress_store),
            Arc::clone(&self.status_source_store),
        )));
        if let Some(runtime) = inputs.ssh_auth_runtime {
            observers.push(Box::new(ssh_auth_observer::SshAuthObserver::new(
                runtime.clone(),
                inputs.writer_tx.clone(),
            )));
        }
        observers.push(Box::new(status_observer::StatusObserver::new(
            status_observer::StatusObserverDeps {
                cli_tool: inputs.cli_tool,
                pid: inputs.pid,
                emitter: inputs.emitter.clone(),
                notifier: inputs.notifier.clone(),
                status: inputs.status.clone(),
                hook_updated_at: inputs.hook_updated_at.clone(),
                last_output_at: inputs.last_output_at.clone(),
                output_flow: inputs.output_flow.clone(),
                state_machine: chunk_state_machine,
                osc_progress_store: Arc::clone(&self.osc_progress_store),
                resource_policy_store: Arc::clone(&self.resource_policy_store),
                job_memory_store: Arc::clone(&self.job_memory_warning_store),
                status_source_store: Arc::clone(&self.status_source_store),
                runtime_kind: inputs.runtime_kind.to_string(),
                wsl_distro: inputs.wsl_distro.map(str::to_string),
            },
        )));
        observers
    }

    /// 依次启动合批、读取、等待退出三个线程。
    pub(super) fn start_session_threads(
        &self,
        scope: &LaunchScope<'_>,
        session: SpawnedSession,
    ) -> Result<()> {
        let LaunchScope {
            launch_id,
            project_path,
            workspace_path,
            local_cwd,
            cli_tool,
            resume_id,
            runtime_kind,
            ..
        } = *scope;
        let SpawnedSession {
            session_id,
            emitter,
            host,
            meta,
        } = session;
        let SpawnedHost {
            process,
            reader,
            writer_tx,
            io: host_io,
        } = host;
        let SpawnedMeta {
            issued_session_id,
            io: meta_io,
            notifier,
            wsl_distro,
            ssh_auth_runtime,
            launch_started_at,
            wsl_rollout_cwd,
            login_account_dir,
            resume_diag,
            pi_state_cleanup,
            wsl_pi_state_cleanup,
        } = meta;
        let MetaIo {
            status,
            hook_updated_at,
            paste_ready,
        } = meta_io;
        let session_pid = process.pid();
        // sanitize 可开关兜底（默认关闭 — dwFlags=0 应该解决了根本问题）
        #[cfg(windows)]
        let disable_sanitize = self
            .settings_service
            .get_settings()
            .terminal
            .disable_conpty_sanitize
            .unwrap_or(true);
        // observer / 退出钩子要的宿主共享状态，在 host_io 交给宿主之前各留一份。
        let last_output_at = host_io.last_output_at.clone();
        let output_buffer = host_io.output_buffer.clone();
        let output_flow = host_io.output_flow.clone();
        let observer_writer_tx = writer_tx.clone();

        // 宿主依次起合批 → 读取 → 等待线程；observer 在合批线程之后、退出钩子在
        // 读线程之后构造（与拆分前内联代码顺序一致）。
        let started = self.host.start_threads(
            SpawnSpec {
                session_id: session_id.clone(),
                process,
                reader,
                writer_tx,
                io: host_io,
                #[cfg(windows)]
                disable_sanitize,
            },
            || {
                // 会话 id 捕获（终端标题 / 会话目录扫描）：方式由适配器声明。
                let osc_capture = resume_capture::start(
                    self.resume_id_strategy(cli_tool),
                    resume_capture::ResumeCaptureContext {
                        session_id: session_id.clone(),
                        runtime_kind: runtime_kind.to_string(),
                        launch_id: launch_id.map(str::to_string),
                        project_path: project_path.to_string(),
                        workspace_path: workspace_path.map(str::to_string),
                        wsl_distro: wsl_distro.clone(),
                        launch_started_at,
                        resuming: resume_id.is_some(),
                        capture_cwd: wsl_rollout_cwd
                            .clone()
                            .unwrap_or_else(|| local_cwd.to_string()),
                        rollout_cwds: rollout_cwds(scope, wsl_rollout_cwd.as_deref()),
                        login_account_dir: login_account_dir.clone(),
                    },
                    &emitter,
                );

                self.reader_observers(ReaderObserverInputs {
                    cli_tool,
                    pid: session_pid,
                    emitter: &emitter,
                    notifier: &notifier,
                    status: &status,
                    hook_updated_at: &hook_updated_at,
                    last_output_at: &last_output_at,
                    paste_ready: &paste_ready,
                    output_flow: &output_flow,
                    writer_tx: &observer_writer_tx,
                    ssh_auth_runtime: ssh_auth_runtime.as_ref(),
                    osc_capture,
                    runtime_kind,
                    wsl_distro: wsl_distro.as_deref(),
                })
            },
            || {
                self.exit_hooks(ExitHookInputs {
                    scope,
                    emitter: &emitter,
                    notifier: notifier.clone(),
                    output_buffer: &output_buffer,
                    status: status.clone(),
                    paste_ready: paste_ready.clone(),
                    issued_session_id: issued_session_id.clone(),
                    wsl_distro: wsl_distro.clone(),
                    resume_diag,
                    pi_state_cleanup,
                    wsl_pi_state_cleanup,
                })
            },
        );
        started.map_err(|error| match error {
            StartThreadsError::ThreadSpawn { stage, error } => {
                launch_threads::spawn_error(stage, error)
            }
            StartThreadsError::NoSink => {
                anyhow!("TerminalService not initialized: emitter not set (call set_emitter first)")
            }
        })
    }

    /// 退出钩子：同一阶段内按此顺序执行，顺序即拆分前 exit_waiter 里的书写顺序。
    /// on_drained: Pi 清理 → resume 取证/冷回放抑制 → WSL 原生 CLI 缺失 → 标记已退出（paste_ready）
    /// before_exit_event: 状态置 Exited → 归档 → 退出通知
    /// after_exit_event: 最终状态 → 会话移除/dead_buffers → WSL MCP 配置清理
    fn exit_hooks(&self, inputs: ExitHookInputs<'_, '_>) -> Vec<Box<dyn ExitHook>> {
        let ExitHookInputs {
            scope,
            emitter,
            notifier,
            output_buffer,
            status,
            paste_ready,
            issued_session_id,
            wsl_distro,
            resume_diag,
            pi_state_cleanup,
            wsl_pi_state_cleanup,
        } = inputs;
        let LaunchScope {
            launch_id,
            cli_tool,
            runtime_kind,
            wsl,
            ..
        } = *scope;
        let mut exit_hooks: Vec<Box<dyn ExitHook>> =
            vec![Box::new(exit_hook::PiStateCleanupHook {
                pi_state_cleanup,
                wsl_pi_state_cleanup,
            })];
        if let Some((resume_id, cli_tool_id, command_line)) = resume_diag {
            exit_hooks.push(Box::new(exit_hook::ResumeForensicsHook {
                app_paths: self.app_paths.clone(),
                resume_id,
                cli_tool_id,
                command_line,
                spawned_at: Instant::now(),
                output_buffer: output_buffer.clone(),
                cold_replay_suppressed: Arc::clone(&self.cold_replay_suppressed),
                emitter: emitter.clone(),
            }));
        }
        if wsl.is_some() {
            exit_hooks.push(Box::new(exit_hook::WslNativeCliMissingHook {
                output_buffer: output_buffer.clone(),
                emitter: emitter.clone(),
                cli_tool_id: cli_tool.as_id().to_string(),
                runtime_kind: runtime_kind.to_string(),
                wsl_distro: wsl_distro.clone(),
                launch_id: launch_id.map(str::to_string),
                issued_resume_id: issued_session_id,
            }));
        }
        // on_drained 阶段的最后一个：前面的钩子还能看到 paste_ready 的原值。
        exit_hooks.push(Box::new(exit_hook::PasteReadyResetHook { paste_ready }));
        exit_hooks.push(Box::new(exit_hook::SessionStatusHook {
            status,
            state_machine: self.state_machine.clone(),
            osc_progress_store: Arc::clone(&self.osc_progress_store),
            status_source_store: Arc::clone(&self.status_source_store),
            resource_policy_store: Arc::clone(&self.resource_policy_store),
            job_memory_store: Arc::clone(&self.job_memory_warning_store),
            emitter: emitter.clone(),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro,
            resolved_state_machine: None,
        }));
        exit_hooks.push(Box::new(exit_hook::OutputArchiveHook {
            output_buffer: output_buffer.clone(),
            app_paths: self.app_paths.clone(),
        }));
        exit_hooks.push(Box::new(exit_hook::ExitNotifyHook { notifier }));
        exit_hooks.push(Box::new(exit_hook::SessionRetireHook {
            host: Arc::clone(&self.host),
            session_meta: Arc::clone(&self.session_meta),
        }));
        exit_hooks.push(Box::new(exit_hook::WslMcpConfigCleanupHook {
            data_dir: self.app_paths.data_dir().to_path_buf(),
        }));
        exit_hooks
    }
}

#[cfg(test)]
#[path = "session_start_tests.rs"]
mod tests;
