//! 等待线程：进程退出后等输出排空，再归档输出、发退出事件并清理会话。

use super::*;
use std::thread;

pub(super) struct ExitWaiter {
    pub(super) session_id: String,
    pub(super) process: Arc<dyn PtyProcess>,
    pub(super) pid: u32,
    pub(super) spawned_at: Instant,
    pub(super) reader_thread: thread::JoinHandle<()>,
    pub(super) batch_thread: thread::JoinHandle<()>,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) notifier: Arc<dyn SessionNotifier>,
    pub(super) status: Arc<Mutex<SessionStatus>>,
    pub(super) exit_code: ExitCodeSlot,
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) paste_ready: Arc<AtomicBool>,
    pub(super) output_flow: Arc<OutputFlowGate>,
    pub(super) sessions: Arc<Mutex<HashMap<String, TerminalSession>>>,
    pub(super) dead_buffers: Arc<Mutex<HashMap<String, DeadBufferEntry>>>,
    pub(super) cold_replay_suppressed: Arc<Mutex<HashMap<String, Instant>>>,
    pub(super) input_mutexes: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    pub(super) state_machine: Arc<Mutex<Option<Arc<crate::services::SessionStateMachine>>>>,
    pub(super) osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    pub(super) status_source_store: StatusSourceStore,
    pub(super) resource_policy_store:
        Arc<parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    pub(super) job_memory_store: Arc<parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    pub(super) runtime_kind: String,
    pub(super) wsl_distro: Option<String>,
    pub(super) data_dir: PathBuf,
    pub(super) app_paths: Arc<AppPaths>,
    pub(super) pi_state_cleanup: Option<PiManagedStateCleanup>,
    pub(super) wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup>,
    /// 续接诊断：(resume id, CLI id, 脱敏后的命令行)。
    pub(super) resume_diag: Option<(String, String, String)>,
    /// 以下几项供 WSL 里原生 CLI 缺失的告警使用：发号的 resume id 要随告警带回 app 侧写墓碑，
    /// 否则 launch_history 里留着一个从未存在过的会话 id，重启恢复会拿它去 `claude --resume`。
    pub(super) is_wsl: bool,
    pub(super) cli_tool_id: String,
    pub(super) launch_id: Option<String>,
    pub(super) issued_resume_id: Option<String>,
}

impl ExitWaiter {
    pub(super) fn spawn(self) -> Result<std::thread::JoinHandle<()>> {
        crate::pty::thread::spawn_named("cc-panes-pty-wait", move || self.run())
            .map_err(|error| launch_threads::spawn_error("process waiter", error))
    }

    fn run(self) {
        let Self {
            session_id: sid,
            process: process_for_wait,
            pid: wait_pid,
            spawned_at: wait_spawned_at,
            reader_thread,
            batch_thread,
            emitter: wait_emitter,
            notifier: wait_notifier,
            status: exit_status,
            exit_code: wait_exit_code,
            output_buffer: wait_output_buffer,
            paste_ready: wait_paste_ready,
            output_flow: wait_output_flow,
            sessions: sessions_for_wait,
            dead_buffers: dead_buffers_for_wait,
            cold_replay_suppressed: cold_replay_suppressed_for_wait,
            input_mutexes: input_mutexes_for_wait,
            state_machine: wait_machines,
            osc_progress_store: wait_osc_store,
            status_source_store: wait_source_store,
            resource_policy_store: wait_policy_store,
            job_memory_store: wait_memory_store,
            runtime_kind: wait_runtime_kind,
            wsl_distro: wait_wsl_distro,
            data_dir: wait_data_dir,
            app_paths: wait_app_paths,
            pi_state_cleanup: wait_pi_managed_state_cleanup,
            wsl_pi_state_cleanup: wait_wsl_pi_state_cleanup,
            resume_diag: wait_resume_diag,
            is_wsl: wait_is_wsl,
            cli_tool_id: wait_cli_tool_id,
            launch_id: wait_launch_id,
            issued_resume_id: wait_issued_resume_id,
        } = self;
        let waited_exit_code = match process_for_wait.wait() {
            Ok(status) => Some(status.code().unwrap_or(-1)),
            Err(error) => {
                warn!(%error, session_id = %sid, "PTY wait failed; no exit proof available");
                None
            }
        };
        let process_exit_code = waited_exit_code.unwrap_or(-1);
        // Closing the ConPTY master signals EOF while the reader is still draining.
        // The final exit event follows every queued output event.
        wait_output_flow.release();
        process_for_wait.close_output();
        if reader_thread.join().is_err() {
            warn!(session_id = %sid, "PTY reader failed before output drained");
        }
        if batch_thread.join().is_err() {
            warn!(session_id = %sid, "PTY output batcher failed before exit");
        }
        if let Ok(mut stored_exit_code) = wait_exit_code.lock() {
            *stored_exit_code = waited_exit_code;
        }
        info!(session_id = %sid, exit_code = process_exit_code, "PTY process exited");
        if let Some(cleanup) = wait_pi_managed_state_cleanup.as_ref() {
            cleanup.cleanup();
        }
        if let Some(cleanup) = wait_wsl_pi_state_cleanup.as_ref() {
            cleanup.cleanup();
        }

        // resume 启动失败取证：resume 会话在 120s 内退出（ConPTY exit code 不可靠，
        // 时间窗 + 错误特征匹配是主信号）。tail 可能含用户 prompt/模型输出，
        // 仅在命中错误特征或非零退出时记录，且限 20 行。
        if let Some((resume_id, cli_tool_id, command_line)) = wait_resume_diag.as_ref() {
            let elapsed = wait_spawned_at.elapsed();
            if process_exit_code != 0 || elapsed < std::time::Duration::from_secs(120) {
                let tail = wait_output_buffer
                    .lock()
                    .map(|buf| buf.get_recent(20))
                    .unwrap_or_default();
                let joined = tail.join("\n").to_lowercase();
                let matched_pattern = [
                    "no conversation found",
                    "session not found",
                    "cannot resume",
                    "not found in",
                    "error",
                ]
                .iter()
                .find(|pattern| joined.contains(*pattern))
                .copied();
                let include_tail = matched_pattern.is_some() || process_exit_code != 0;
                warn!(
                    session_id = %sid,
                    resume_id = %resume_id,
                    cli_tool = %cli_tool_id,
                    exit_code = process_exit_code,
                    elapsed_ms = elapsed.as_millis() as u64,
                    matched_pattern = ?matched_pattern,
                    command = %command_line,
                    tail = ?include_tail.then_some(tail),
                    "resume session exited shortly after launch (heuristic; manual quit also triggers this)"
                );
                // 失败画面不进冷重放（必须在下方 terminal-exit 之前登记：daemon 收到
                // exit 就同步落盘 .output）。否则下次重启会把这句报错当「Session
                // restored」原样重放，而它根本不是对话内容。
                if should_suppress_cold_replay(matched_pattern, elapsed) {
                    if let Ok(mut suppressed) = cold_replay_suppressed_for_wait.lock() {
                        suppressed.insert(sid.clone(), Instant::now());
                    }
                    info!(
                        session_id = %sid,
                        matched_pattern = ?matched_pattern,
                        "resume failure output excluded from cold replay"
                    );
                }
                // resume 失败可见化（docs/86 A4）：此前只有上面这条后端 WARN，
                // 前端零提示，表现为「标签一闪即空」。判据比 WARN 更窄——
                // 必须命中错误特征，手动退出（exit 0 无错误输出）不误报。
                if matched_pattern.is_some() {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _ = wait_emitter.emit(
                            EV::TERMINAL_LAUNCH_WARNING,
                            serde_json::json!({
                                "kind": "resumeLaunchFailed",
                                "sessionId": sid.clone(),
                                "resumeId": resume_id,
                                "cliTool": cli_tool_id,
                                "exitCode": process_exit_code,
                                "matchedPattern": matched_pattern,
                            }),
                        );
                    }));
                }
            }
        }

        // 原生 CLI 缺失（WSL）：解析前置块只找到 Windows shim 时打固定标记后
        // `exit 127`。主判据是输出尾部的标记行；exit code 只作佐证——实测 127 经
        // scope/wsl.exe 转发到这里已是 1，不能拿它当信号，也不设时间窗（Ctrl+C、
        // 慢启动后立刻退出都会落进时间窗）。告警带上发号的 resume id，app 侧据此
        // 写墓碑 + 把这次启动记成 failed（重启恢复不再把它算作 resumed）。
        if wait_is_wsl {
            let tail = wait_output_buffer
                .lock()
                .map(|buf| buf.get_recent(40))
                .unwrap_or_default();
            if let Some(missing_cli) = wsl_codex::detect_native_cli_missing(&tail) {
                let fix_hint = wsl_codex::native_cli_install_hint(&missing_cli);
                warn!(
                    session_id = %sid,
                    cli_tool = %wait_cli_tool_id,
                    missing_cli = %missing_cli,
                    distro = ?wait_wsl_distro,
                    exit_code = process_exit_code,
                    issued_resume_id = ?wait_issued_resume_id,
                    "WSL launch failed: no native Linux CLI on PATH (marker matched)"
                );
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = wait_emitter.emit(
                        EV::TERMINAL_LAUNCH_WARNING,
                        serde_json::json!({
                            "kind": "nativeCliMissing",
                            "sessionId": sid.clone(),
                            "launchId": wait_launch_id,
                            "cliTool": wait_cli_tool_id,
                            "missingCli": missing_cli,
                            "runtimeKind": wait_runtime_kind,
                            "wslDistro": wait_wsl_distro,
                            "exitCode": process_exit_code,
                            "reason": "native-cli-missing",
                            "issuedResumeId": wait_issued_resume_id,
                            "fixHint": fix_hint,
                        }),
                    );
                }));
            }
        }

        // 标记为已退出
        wait_paste_ready.store(false, Ordering::Release);
        // 拆除释放（B-1）：进程自己结束时 reader 可能正 park 着——它在等 ACK，
        // 而没人会再来 ACK，于是要空等一整个失效窗口才发现 PTY 已关。放行让它
        // 立刻走到 read() 拿到 EOF 并退出循环。
        wait_output_flow.release();
        {
            let mut s = exit_status.lock().unwrap_or_else(|e| {
                warn!("exit_status lock poisoned, using fallback value");
                e.into_inner()
            });
            *s = SessionStatus::Exited;
        }
        let wait_state_machine = wait_machines.lock().ok().and_then(|slot| slot.clone());
        if let Some(sm) = wait_state_machine.as_ref() {
            sm.force_exited(&sid);
        }
        // F5：会话结束清掉徽章旁路条目，最终状态 emit 自然带 None
        wait_osc_store.write().remove(&sid);
        wait_source_store.write().remove(&sid);
        wait_policy_store.write().remove(&sid);
        wait_memory_store.write().remove(&sid);

        let archive_lines = wait_output_buffer.lock().map(|buffer| buffer.get_recent(0));
        if let Ok(lines) = archive_lines {
            if let Err(error) =
                output_archive::persist(&wait_app_paths, &sid, &lines, waited_exit_code)
            {
                warn!(session_id = %sid, %error, "failed to archive completed terminal output");
            }
        } else {
            warn!(session_id = %sid, "cannot archive terminal output: buffer lock poisoned");
        }
        // 发送退出通知
        wait_notifier.notify_session_exited(&sid, process_exit_code);
        wait_notifier.cleanup_session(&sid);

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = wait_emitter.emit(
                EV::TERMINAL_EXIT,
                serde_json::to_value(&TerminalExit {
                    session_id: sid.clone(),
                    exit_code: process_exit_code,
                })
                .unwrap_or_default(),
            );
        }));

        // 发送最终状态
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = wait_emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    sid.clone(),
                    SessionStatus::Exited,
                    current_epoch_millis(),
                    Some(wait_pid),
                    Some(process_exit_code),
                    wait_state_machine.as_ref(),
                    Some(&wait_osc_store),
                    Some(&wait_policy_store),
                    Some(&wait_memory_store),
                    Some(wait_runtime_kind.as_str()),
                    wait_wsl_distro.as_deref(),
                    None,
                ))
                .unwrap_or_default(),
            );
        }));

        // 延迟清理会话：等待读取线程完成后移除 session，
        // 防止僵尸会话永久驻留在 HashMap 中
        // 自然退出也要清理 per-session 输入锁，否则长期运行下每个已退出
        // 会话都会残留一个 Arc<Mutex<()>>（此前仅 kill() 清理）。
        if let Ok(mut input_mutexes) = input_mutexes_for_wait.lock() {
            input_mutexes.remove(&sid);
        }
        crate::services::redact_gateway::RedactGateway::global().release_session(&sid);
        if let Ok(mut sessions) = sessions_for_wait.lock() {
            // 移除前保存 output_buffer 到 dead_buffers，供事后读取
            if let Some(session) = sessions.remove(&sid) {
                let exit_code = Arc::clone(&session.exit_code);
                // 会话退出后仍保留足够输出供用户回看，5 分钟后清理。
                if let Ok(mut buf) = session.output_buffer.lock() {
                    buf.shrink(DEAD_OUTPUT_MAX_LINES, DEAD_OUTPUT_MAX_BYTES);
                }
                if let Ok(mut replay) = session.replay_buffer.lock() {
                    replay.shrink(DEAD_REPLAY_MAX_BYTES);
                }
                if let Ok(mut dead) = dead_buffers_for_wait.lock() {
                    dead.insert(
                        sid.clone(),
                        DeadBufferEntry {
                            output_buffer: session.output_buffer,
                            replay_buffer: session.replay_buffer,
                            created_at: Instant::now(),
                            exit_code,
                            pid: Some(wait_pid),
                            last_output_at: current_epoch_millis(),
                        },
                    );
                }
            }
        }
        wsl_codex::cleanup_session_mcp_configs(&wait_data_dir, &sid);
    }
}
