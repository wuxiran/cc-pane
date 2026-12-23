//! 退出钩子：进程退出、输出排空之后要做的业务收尾。
//!
//! `ExitWaiter` 只负责宿主步骤（wait → 放行闸门 → close_output → join reader/batcher →
//! 标记已退出 → terminal-exit 事件）；业务块拆成钩子，按三个阶段挂进宿主步骤之间。
//! 同一阶段内按 `Vec` 顺序执行，顺序即原 `exit_waiter.rs::run()` 里的书写顺序。

use super::*;

/// 钩子拿到的退出信息（宿主侧已知、所有钩子共用的部分）。
pub(super) struct ExitCtx<'a> {
    pub(super) session_id: &'a str,
    pub(super) pid: u32,
    /// `wait()` 拿到的退出码；`None` 表示 wait 失败、没有退出证据。
    pub(super) waited_exit_code: Option<i32>,
    /// 对外上报用的退出码（wait 失败时为 -1）。
    pub(super) exit_code: i32,
}

/// 三个阶段分别对应宿主步骤之间的三个缝隙；默认空实现，钩子只覆盖用得到的阶段。
/// 一个钩子可以跨阶段（`&mut self` 在阶段之间保留状态）。
pub(super) trait ExitHook: Send {
    /// reader + batcher 已 join、退出码已写入之后，标记已退出（paste_ready 关、闸门放行）之前。
    fn on_drained(&mut self, _ctx: &ExitCtx<'_>) {}
    /// 标记已退出之后、terminal-exit 事件之前。
    /// 冷回放抑制这类「daemon 收到 exit 就落盘」之前必须完成的事放这里或更早。
    fn before_exit_event(&mut self, _ctx: &ExitCtx<'_>) {}
    /// terminal-exit 事件之后。
    fn after_exit_event(&mut self, _ctx: &ExitCtx<'_>) {}
}

/// 清理 Pi 托管状态（本机 / WSL）。
pub(super) struct PiStateCleanupHook {
    pub(super) pi_state_cleanup: Option<PiManagedStateCleanup>,
    pub(super) wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup>,
}

impl ExitHook for PiStateCleanupHook {
    fn on_drained(&mut self, _ctx: &ExitCtx<'_>) {
        if let Some(cleanup) = self.pi_state_cleanup.as_ref() {
            cleanup.cleanup();
        }
        if let Some(cleanup) = self.wsl_pi_state_cleanup.as_ref() {
            cleanup.cleanup();
        }
    }
}

/// resume 启动失败取证 + 冷回放抑制 + resume 失败告警。
pub(super) struct ResumeForensicsHook {
    /// (resume id, CLI id, 脱敏后的命令行)。
    pub(super) resume_id: String,
    pub(super) cli_tool_id: String,
    pub(super) command_line: String,
    pub(super) spawned_at: Instant,
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) cold_replay_suppressed: Arc<Mutex<HashMap<String, Instant>>>,
    pub(super) emitter: Arc<dyn EventEmitter>,
}

impl ExitHook for ResumeForensicsHook {
    // resume 启动失败取证：resume 会话在 120s 内退出（ConPTY exit code 不可靠，
    // 时间窗 + 错误特征匹配是主信号）。tail 可能含用户 prompt/模型输出，
    // 仅在命中错误特征或非零退出时记录，且限 20 行。
    fn on_drained(&mut self, ctx: &ExitCtx<'_>) {
        let sid = ctx.session_id;
        let process_exit_code = ctx.exit_code;
        let elapsed = self.spawned_at.elapsed();
        if process_exit_code == 0 && elapsed >= std::time::Duration::from_secs(120) {
            return;
        }
        let tail = self
            .output_buffer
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
            resume_id = %self.resume_id,
            cli_tool = %self.cli_tool_id,
            exit_code = process_exit_code,
            elapsed_ms = elapsed.as_millis() as u64,
            matched_pattern = ?matched_pattern,
            command = %self.command_line,
            tail = ?include_tail.then_some(tail),
            "resume session exited shortly after launch (heuristic; manual quit also triggers this)"
        );
        // 失败画面不进冷重放（必须在 terminal-exit 之前登记：daemon 收到
        // exit 就同步落盘 .output）。否则下次重启会把这句报错当「Session
        // restored」原样重放，而它根本不是对话内容。
        if should_suppress_cold_replay(matched_pattern, elapsed) {
            if let Ok(mut suppressed) = self.cold_replay_suppressed.lock() {
                suppressed.insert(sid.to_string(), Instant::now());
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
                let _ = self.emitter.emit(
                    EV::TERMINAL_LAUNCH_WARNING,
                    serde_json::json!({
                        "kind": "resumeLaunchFailed",
                        "sessionId": sid.to_string(),
                        "resumeId": self.resume_id,
                        "cliTool": self.cli_tool_id,
                        "exitCode": process_exit_code,
                        "matchedPattern": matched_pattern,
                    }),
                );
            }));
        }
    }
}

/// 原生 CLI 缺失（WSL）告警。
pub(super) struct WslNativeCliMissingHook {
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) cli_tool_id: String,
    pub(super) runtime_kind: String,
    pub(super) wsl_distro: Option<String>,
    pub(super) launch_id: Option<String>,
    /// 发号的 resume id 要随告警带回 app 侧写墓碑，否则 launch_history 里留着一个
    /// 从未存在过的会话 id，重启恢复会拿它去 `claude --resume`。
    pub(super) issued_resume_id: Option<String>,
}

impl ExitHook for WslNativeCliMissingHook {
    // 原生 CLI 缺失（WSL）：解析前置块只找到 Windows shim 时打固定标记后
    // `exit 127`。主判据是输出尾部的标记行；exit code 只作佐证——实测 127 经
    // scope/wsl.exe 转发到这里已是 1，不能拿它当信号，也不设时间窗（Ctrl+C、
    // 慢启动后立刻退出都会落进时间窗）。告警带上发号的 resume id，app 侧据此
    // 写墓碑 + 把这次启动记成 failed（重启恢复不再把它算作 resumed）。
    fn on_drained(&mut self, ctx: &ExitCtx<'_>) {
        let sid = ctx.session_id;
        let process_exit_code = ctx.exit_code;
        let tail = self
            .output_buffer
            .lock()
            .map(|buf| buf.get_recent(40))
            .unwrap_or_default();
        let Some(missing_cli) = wsl_codex::detect_native_cli_missing(&tail) else {
            return;
        };
        let fix_hint = wsl_codex::native_cli_install_hint(&missing_cli);
        warn!(
            session_id = %sid,
            cli_tool = %self.cli_tool_id,
            missing_cli = %missing_cli,
            distro = ?self.wsl_distro,
            exit_code = process_exit_code,
            issued_resume_id = ?self.issued_resume_id,
            "WSL launch failed: no native Linux CLI on PATH (marker matched)"
        );
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = self.emitter.emit(
                EV::TERMINAL_LAUNCH_WARNING,
                serde_json::json!({
                    "kind": "nativeCliMissing",
                    "sessionId": sid.to_string(),
                    "launchId": self.launch_id,
                    "cliTool": self.cli_tool_id,
                    "missingCli": missing_cli,
                    "runtimeKind": self.runtime_kind,
                    "wslDistro": self.wsl_distro,
                    "exitCode": process_exit_code,
                    "reason": "native-cli-missing",
                    "issuedResumeId": self.issued_resume_id,
                    "fixHint": fix_hint,
                }),
            );
        }));
    }
}

/// 会话状态收尾：置为 Exited、状态机 force_exited、清徽章旁路条目；
/// terminal-exit 之后再发最终状态。
pub(super) struct SessionStatusHook {
    pub(super) status: Arc<Mutex<SessionStatus>>,
    pub(super) state_machine: Arc<Mutex<Option<Arc<crate::services::SessionStateMachine>>>>,
    pub(super) osc_progress_store: Arc<parking_lot::RwLock<HashMap<String, OscProgressEntry>>>,
    pub(super) status_source_store: StatusSourceStore,
    pub(super) resource_policy_store:
        Arc<parking_lot::RwLock<HashMap<String, ResourcePolicyStatus>>>,
    pub(super) job_memory_store: Arc<parking_lot::RwLock<HashMap<String, JobMemoryWarning>>>,
    pub(super) emitter: Arc<dyn EventEmitter>,
    pub(super) runtime_kind: String,
    pub(super) wsl_distro: Option<String>,
    /// before_exit_event 时取到的状态机快照，after_exit_event 发最终状态时复用。
    pub(super) resolved_state_machine: Option<Arc<crate::services::SessionStateMachine>>,
}

impl ExitHook for SessionStatusHook {
    fn before_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        let sid = ctx.session_id;
        {
            let mut s = self.status.lock().unwrap_or_else(|e| {
                warn!("exit_status lock poisoned, using fallback value");
                e.into_inner()
            });
            *s = SessionStatus::Exited;
        }
        self.resolved_state_machine = self.state_machine.lock().ok().and_then(|slot| slot.clone());
        if let Some(sm) = self.resolved_state_machine.as_ref() {
            sm.force_exited(sid);
        }
        // F5：会话结束清掉徽章旁路条目，最终状态 emit 自然带 None
        self.osc_progress_store.write().remove(sid);
        self.status_source_store.write().remove(sid);
        self.resource_policy_store.write().remove(sid);
        self.job_memory_store.write().remove(sid);
    }

    // 发送最终状态
    fn after_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = self.emitter.emit(
                EV::TERMINAL_STATUS,
                serde_json::to_value(build_session_status_info(
                    ctx.session_id.to_string(),
                    SessionStatus::Exited,
                    current_epoch_millis(),
                    Some(ctx.pid),
                    Some(ctx.exit_code),
                    self.resolved_state_machine.as_ref(),
                    Some(&self.osc_progress_store),
                    Some(&self.resource_policy_store),
                    Some(&self.job_memory_store),
                    Some(self.runtime_kind.as_str()),
                    self.wsl_distro.as_deref(),
                    None,
                ))
                .unwrap_or_default(),
            );
        }));
    }
}

/// 把完整输出归档到磁盘。
pub(super) struct OutputArchiveHook {
    pub(super) output_buffer: Arc<Mutex<OutputBuffer>>,
    pub(super) app_paths: Arc<AppPaths>,
}

impl ExitHook for OutputArchiveHook {
    fn before_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        let sid = ctx.session_id;
        let archive_lines = self.output_buffer.lock().map(|buffer| buffer.get_recent(0));
        if let Ok(lines) = archive_lines {
            if let Err(error) =
                output_archive::persist(&self.app_paths, sid, &lines, ctx.waited_exit_code)
            {
                warn!(session_id = %sid, %error, "failed to archive completed terminal output");
            }
        } else {
            warn!(session_id = %sid, "cannot archive terminal output: buffer lock poisoned");
        }
    }
}

/// 发送退出通知。
pub(super) struct ExitNotifyHook {
    pub(super) notifier: Arc<dyn SessionNotifier>,
}

impl ExitHook for ExitNotifyHook {
    fn before_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        self.notifier
            .notify_session_exited(ctx.session_id, ctx.exit_code);
        self.notifier.cleanup_session(ctx.session_id);
    }
}

/// 延迟清理会话：从会话表移除（输出转存 dead_buffers）、清输入锁、释放脱敏网关。
pub(super) struct SessionRetireHook {
    pub(super) sessions: Arc<Mutex<HashMap<String, HostSession>>>,
    /// 与 `sessions` 成对移除（host → meta 顺序，见 `TerminalService` 锁顺序）。
    pub(super) session_meta: Arc<Mutex<HashMap<String, SessionMeta>>>,
    pub(super) dead_buffers: Arc<Mutex<HashMap<String, DeadBufferEntry>>>,
    pub(super) input_mutexes: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl ExitHook for SessionRetireHook {
    // 延迟清理会话：等待读取线程完成后移除 session，
    // 防止僵尸会话永久驻留在 HashMap 中
    // 自然退出也要清理 per-session 输入锁，否则长期运行下每个已退出
    // 会话都会残留一个 Arc<Mutex<()>>（此前仅 kill() 清理）。
    fn after_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        let sid = ctx.session_id;
        if let Ok(mut input_mutexes) = self.input_mutexes.lock() {
            input_mutexes.remove(sid);
        }
        crate::services::redact_gateway::RedactGateway::global().release_session(sid);
        if let Ok(mut tables) = lock_session_tables(&self.sessions, &self.session_meta) {
            // 移除前保存 output_buffer 到 dead_buffers，供事后读取
            // 两半一起移除；meta 在锁内 drop（只是几个 Arc 与清理描述符，不做 I/O）。
            if let Some(SessionPair { host: session, .. }) = tables.remove(sid) {
                let exit_code = Arc::clone(&session.exit_code);
                // 会话退出后仍保留足够输出供用户回看，5 分钟后清理。
                if let Ok(mut buf) = session.output_buffer.lock() {
                    buf.shrink(DEAD_OUTPUT_MAX_LINES, DEAD_OUTPUT_MAX_BYTES);
                }
                if let Ok(mut replay) = session.replay_buffer.lock() {
                    replay.shrink(DEAD_REPLAY_MAX_BYTES);
                }
                if let Ok(mut dead) = self.dead_buffers.lock() {
                    dead.insert(
                        sid.to_string(),
                        DeadBufferEntry {
                            output_buffer: session.output_buffer,
                            replay_buffer: session.replay_buffer,
                            created_at: Instant::now(),
                            exit_code,
                            pid: Some(ctx.pid),
                            last_output_at: current_epoch_millis(),
                        },
                    );
                }
            }
        }
    }
}

/// 清理本次会话写到 WSL 侧的 MCP 配置。必须排在最后（会话已从表里移除之后）。
pub(super) struct WslMcpConfigCleanupHook {
    pub(super) data_dir: PathBuf,
}

impl ExitHook for WslMcpConfigCleanupHook {
    fn after_exit_event(&mut self, ctx: &ExitCtx<'_>) {
        wsl_codex::cleanup_session_mcp_configs(&self.data_dir, ctx.session_id);
    }
}

#[cfg(test)]
#[path = "exit_hook_tests.rs"]
mod tests;
