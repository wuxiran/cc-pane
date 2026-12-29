//! 创建终端会话。

use super::*;

impl TerminalService {
    /// 创建新的终端会话
    #[allow(clippy::too_many_arguments)]
    pub fn create_session(
        &self,
        launch_id: Option<&str>,
        project_path: &str,
        cols: u16,
        rows: u16,
        workspace_name: Option<&str>,
        provider_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: LaunchProviderSelection,
        launch_profile_id: Option<&str>,
        workspace_path: Option<&str>,
        workspace_snapshot_id: Option<&str>,
        cli_tool: CliTool,
        resume_id: Option<&str>,
        skip_mcp: bool,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        yolo_mode: Option<bool>,
        request_adapter_options: Option<&HashMap<String, serde_json::Value>>,
        extra_env: Option<&HashMap<String, String>>,
        ssh: Option<&SshConnectionInfo>,
        wsl: Option<&WslLaunchInfo>,
    ) -> Result<String> {
        self.create_session_with_outcome(
            launch_id,
            project_path,
            cols,
            rows,
            workspace_name,
            provider_id,
            None,
            model_id,
            provider_selection,
            launch_profile_id,
            workspace_path,
            workspace_snapshot_id,
            cli_tool,
            resume_id,
            skip_mcp,
            append_system_prompt,
            initial_prompt,
            yolo_mode,
            request_adapter_options,
            extra_env,
            ssh,
            wsl,
            None,
            &[],
            None,
        )
        .map(|outcome| outcome.session_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_session_with_outcome(
        &self,
        launch_id: Option<&str>,
        project_path: &str,
        cols: u16,
        rows: u16,
        workspace_name: Option<&str>,
        provider_id: Option<&str>,
        provider_account_id: Option<&str>,
        model_id: Option<&str>,
        provider_selection: LaunchProviderSelection,
        launch_profile_id: Option<&str>,
        workspace_path: Option<&str>,
        workspace_snapshot_id: Option<&str>,
        cli_tool: CliTool,
        resume_id: Option<&str>,
        skip_mcp: bool,
        append_system_prompt: Option<&str>,
        initial_prompt: Option<&str>,
        yolo_mode: Option<bool>,
        request_adapter_options: Option<&HashMap<String, serde_json::Value>>,
        extra_env: Option<&HashMap<String, String>>,
        ssh: Option<&SshConnectionInfo>,
        wsl: Option<&WslLaunchInfo>,
        launch_cwd: Option<&str>,
        extra_mcp_servers: &[crate::models::ExtraMcpServer],
        publisher: Option<&crate::services::terminal_backend::SessionPublisher>,
    ) -> Result<CreateSessionOutcome> {
        // 归一化前端遗留哨兵："new"/空串都视为「新会话」（避免 `--resume new`，
        // 并让 Claude 发号分支正确生效）
        let resume_id = resume_id.filter(|rid| {
            let trimmed = rid.trim();
            !trimmed.is_empty() && trimmed != "new"
        });
        let runtime = if ssh.is_some() {
            LaunchRuntime::Ssh
        } else if wsl.is_some() {
            LaunchRuntime::Wsl
        } else {
            LaunchRuntime::Local
        };
        let _launch_reservation = self.reserve_launch(launch_id)?;
        self.ensure_launch_active(launch_id, "launch.begin")?;
        let local_cwd = launch_cwd.or(workspace_path).unwrap_or(project_path);
        if runtime == LaunchRuntime::Local {
            validate_launch_cwd(local_cwd, None, runtime).map_err(anyhow::Error::new)?;
        } else {
            validate_launch_cwd(project_path, workspace_path, runtime)
                .map_err(anyhow::Error::new)?;
        }
        if let Some(cwd) = launch_cwd {
            anyhow::ensure!(
                !cwd.trim().is_empty() && !cwd.chars().any(char::is_control),
                "Invalid launch cwd"
            );
        }
        let resolved_workspace = workspace_name.and_then(|name| {
            self.workspace_service
                .read()
                .as_ref()
                .and_then(|svc| svc.get_workspace(name).ok())
        });
        // Workspace skills live in this machine's data dir: mount root for Claude/Codex,
        // inlined prompt for CLIs that cannot mount. Local and WSL (via /mnt/…); SSH never.
        let workspace_skill_service =
            crate::services::WorkspaceSkillService::new(self.app_paths.clone());
        let workspace_skill_name = resolved_workspace
            .as_ref()
            .map(|w| w.name.as_str())
            .or(workspace_name)
            .filter(|name| !name.trim().is_empty() && ssh.is_none());
        let workspace_skill_mount_root =
            workspace_skill_name.and_then(|name| workspace_skill_service.mount_root(name));
        let runtime_kind = if ssh.is_some() {
            "ssh"
        } else if wsl.is_some() {
            "wsl"
        } else {
            "local"
        };
        let launch_trace_started_at = Instant::now();
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.begin",
            "started",
        );
        let (resolved_profile, profile_diagnostic) = self
            .launch_profile_service
            .read()
            .as_ref()
            .map(|svc| {
                svc.resolve_launch_profile_with_diagnostic(
                    launch_profile_id,
                    resolved_workspace.as_ref(),
                    None,
                    Some(cli_tool.as_id()),
                    Some(runtime_kind),
                )
            })
            .unwrap_or((None, None));
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.profile.resolved",
            "ok",
        );
        let scope = LaunchScope {
            launch_id,
            project_path,
            workspace_name,
            workspace_path,
            launch_cwd,
            local_cwd,
            cli_tool,
            resume_id,
            runtime,
            runtime_kind,
            launch_trace_started_at,
            ssh,
            wsl,
            resolved_profile: &resolved_profile,
            resolved_workspace: &resolved_workspace,
            workspace_skill_name,
        };
        let performance_settings = self.settings_service.get_settings().performance;
        let (mut adapter_options, provider_plan) = self.resolve_launch_provider(
            &scope,
            ProviderRequest {
                selection: provider_selection,
                provider_id,
                account_id: provider_account_id,
                model_id,
                adapter_options: request_adapter_options,
            },
            &performance_settings,
        )?;
        let LaunchCredentials {
            mut env_vars,
            provider_vars,
            provider_custom_vars,
            provider,
            provider_conflict_env_remove,
            login_account_dir,
            mut redact_route,
        } = self.resolve_launch_credentials(&scope, &provider_plan, extra_env)?;
        scope.stage(None, "launch.provider.resolved", "ok");
        let mcp = self.resolve_launch_mcp(
            &scope,
            launch_profile_id,
            skip_mcp,
            extra_mcp_servers,
            &mut adapter_options,
        )?;
        let sync_project_hooks =
            LaunchProfileService::should_sync_project_hooks_for_profile(resolved_profile.as_ref());
        // per-launch YOLO 覆盖：Some = 请求显式指定，None = 跟随 profile 解析值
        let effective_yolo_mode = yolo_mode.unwrap_or_else(|| {
            resolved_profile
                .as_ref()
                .map(|profile| profile.yolo_mode)
                .unwrap_or(false)
        });
        // 分层原生配置：中转站片段 ← 运行配置片段 ← CC-Panes 显式字段（services::native_config）。
        // 结果放进 adapter options，本机 / WSL / SSH 各自取用；Claude 的 [1m] 后缀也在这里补齐。
        crate::services::native_config::apply_to_adapter_options(
            &mut adapter_options,
            cli_tool.as_id(),
            provider_plan.provider.as_ref(),
            resolved_profile.as_ref(),
            provider_plan.model_id.as_deref(),
            effective_yolo_mode,
        );
        if let Some(diagnostic) = profile_diagnostic.as_ref() {
            self.warn_profile_mismatch(&scope, diagnostic, effective_yolo_mode);
        }
        let skills = self.resolve_launch_skills(
            &scope,
            &workspace_skill_service,
            append_system_prompt,
            mcp.effective_skip_ccpanes_mcp,
        );
        let emitter = self.emitter.read().clone().ok_or_else(|| {
            anyhow!("TerminalService not initialized: emitter not set (call set_emitter first)")
        })?;
        let notifier = self.notifier.read().clone().ok_or_else(|| {
            anyhow!("TerminalService not initialized: notifier not set (call set_notifier first)")
        })?;
        let session_id = Uuid::new_v4().to_string();
        if let Some(token) = redact_route.token() {
            crate::services::redact_gateway::RedactGateway::global()
                .bind_session(token, &session_id);
        }
        let managed_pi_state_cleanup = (matches!(cli_tool, CliTool::Pi | CliTool::Omp)
            && provider_plan.mode == ProviderMode::Managed
            && ssh.is_none()
            && wsl.is_none())
        .then(|| {
            PiManagedStateCleanup::for_managed_dir(
                self.app_paths.data_dir().to_path_buf(),
                session_id.clone(),
                Self::pi_family_managed_state_dir_name(cli_tool)
                    .expect("pi-family gate checked above"),
            )
        });
        let mut pending_pi_managed_state_cleanup =
            PendingPiManagedStateCleanup::new(managed_pi_state_cleanup.clone());
        // 新会话由 CC-Panes 发号（如 claude/grok 的 --session-id），启动前即确定 resume id。
        // 是否支持发号由 adapter 能力声明决定；resume 场景复用原 id，无需发号；
        // 不支持发号的 CLI（如 codex）走各自的捕获通道。
        let issued_session_id =
            Self::should_issue_session_id(&self.cli_registry, cli_tool, runtime_kind, resume_id)
                .then(|| Uuid::new_v4().to_string());

        let perf_env_applied_keys =
            self.apply_terminal_env(&scope, &performance_settings, &mut env_vars);
        let orchestrator_info_for_launch = self.apply_session_env(
            &scope,
            &session_id,
            workspace_snapshot_id,
            skills.profile_skill_prompt.as_deref(),
            mcp.sidecar_resource_dir.as_deref(),
            &mut env_vars,
        );
        let shell_id = self.settings_service.get_settings().terminal.shell.clone();
        if wsl.is_some() {
            export_env_to_wsl(&mut env_vars, &perf_env_applied_keys);
        }

        // 三分支汇合后 cwd 一律是「项目/工作空间的 Windows 路径」，光看 cwd 分不出启动形态，
        // 后面 Windows Codex 的 PowerShell bootstrap 要靠这个标志把 WSL/SSH 排除掉。
        #[cfg(windows)]
        let is_local_launch = ssh.is_none() && wsl.is_none();

        // SSH 模式 vs 本地模式分支
        let history = (cli_tool != CliTool::None)
            .then(|| resume_launcher::history(&self.app_paths))
            .flatten();
        let binding = resume_launcher::resolve(history.as_ref(), &scope)?;
        let inputs = LaunchInputs {
            binding: &binding,
            scope,
            initial_prompt,
            session_id: &session_id,
            issued_session_id: &issued_session_id,
            shell_id: &shell_id,
            workspace_skill_mount_root: &workspace_skill_mount_root,
            library_skill_mount: &skills.library_skill_mount,
            provider: &provider,
            provider_plan: &provider_plan,
            provider_vars: &provider_vars,
            provider_custom_vars: &provider_custom_vars,
            provider_conflict_env_remove: &provider_conflict_env_remove,
            launch_append_system_prompt: &skills.launch_append_system_prompt,
            effective_yolo_mode,
            sync_project_hooks,
            effective_skip_mcp: mcp.effective_skip_mcp,
            effective_skip_ccpanes_mcp: mcp.effective_skip_ccpanes_mcp,
            wsl_skip_mcp: mcp.wsl_skip_mcp,
            injection_profile: &mcp.injection_profile,
            orchestrator_info_for_launch: &orchestrator_info_for_launch,
            shared_mcp_config: &mcp.shared_mcp_config,
            effective_shared_mcp_urls: &mcp.effective_shared_mcp_urls,
            shared_mcp_stdio: &mcp.shared_mcp_stdio,
            shared_mcp_remote: &mcp.shared_mcp_remote,
            workspace_mcp_servers: &mcp.workspace_mcp_servers,
            allowed_mcp_server_ids: &mcp.allowed_mcp_server_ids,
            disable_unlisted_mcp_servers: mcp.disable_unlisted_mcp_servers,
            selected_mcp_config_toml: &mcp.selected_mcp_config_toml,
            extra_mcp: &mcp.extra_mcp,
        };
        let LaunchCommand {
            cwd,
            command,
            args,
            env_remove,
            ssh_remote_command,
            wsl:
                WslLaunchOutcome {
                    rollout_cwd: wsl_rollout_cwd,
                    scope_outcome: wsl_scope_outcome,
                    scope_summary: wsl_scope_summary,
                    distro: resolved_wsl_distro,
                    pi_state_cleanup: managed_wsl_pi_state_cleanup,
                },
        } = match (ssh, wsl) {
            (Some(ssh), _) => self.ssh_launch_command(ssh, inputs, &env_vars, &adapter_options)?,
            (None, Some(wsl)) => {
                self.wsl_launch_command(wsl, inputs, &mut env_vars, &mut adapter_options)?
            }
            (None, None) => self.local_launch_command(inputs, &mut env_vars, &adapter_options)?,
        };
        let launch_claude = cli_tool != CliTool::None;
        let ssh_auth_runtime = if ssh_remote_command.is_some() {
            None
        } else {
            self.prepare_ssh_auth_runtime(ssh)?
        };

        // 创建 PTY
        debug!(
            session_id = %session_id,
            command = %command,
            cwd = %cwd.display(),
            launch_claude,
            "create_session: spawning PTY"
        );
        let command_for_log = command.clone();
        let cwd_for_log = cwd.display().to_string();
        let launch_started_at = std::time::SystemTime::now();
        // resume 启动诊断上下文：会话短时间内退出时输出取证 WARN
        // （绑定的 resume id 失效会表现为 CLI 启动即报错退出）。
        // 命令行经脱敏（token 掩码 + prompt 截断）后才允许进日志。
        let resume_diag = resume_id.map(|rid| {
            let redacted = cc_cli_adapters::redact_args_for_log(&args).join(" ");
            let mut command_line = format!("{} {}", command, redacted);
            if command_line.chars().count() > 500 {
                command_line = command_line.chars().take(500).collect();
            }
            (rid.to_string(), cli_tool.as_id().to_string(), command_line)
        });

        #[cfg(windows)]
        let (pty_cwd, pty_command, pty_args) =
            if windows_codex::should_bootstrap(is_local_launch, cli_tool, &cwd) {
                info!(
                    session_id = %session_id,
                    cwd = %cwd.display(),
                    "create_session: Codex non-ASCII cwd — direct launch with -C \
                     (ConPTY root = codex.exe; replaces the broken wrapper chain)"
                );
                let (cwd_override, args) = windows_codex::rewrite_with_cd_arg(args, &cwd);
                (cwd_override, command, args)
            } else {
                (cwd.clone(), command, args)
            };

        #[cfg(not(windows))]
        let (pty_cwd, pty_command, pty_args) = (cwd.clone(), command, args);

        // 资源策略随会话启动一次性下发（docs/71）：让窗格里的 cargo/rg 抢不过 UI。
        let mut resource_policy = self
            .settings_service
            .get_settings()
            .terminal
            .resource_policy();
        // W5：Job 内存**通知**水位 = 百分比 × 物理内存，只对本机进程树有意义
        // （WSL 根是 wsl.exe、SSH 没有本机进程）。0% = 关。
        let job_memory_emit_ctx: Arc<std::sync::OnceLock<JobMemoryEmitContext>> =
            Arc::new(std::sync::OnceLock::new());
        let on_job_memory_notify = if ssh.is_none() && wsl.is_none() {
            resource_policy.memory_notify_bytes = SessionResourcePolicy::memory_notify_bytes_for(
                performance_settings.job_memory_notify_percent,
                crate::models::performance_settings::total_memory_bytes(),
            );
            resource_policy.memory_notify_bytes.map(|_| {
                self.job_memory_notify_callback(
                    session_id.clone(),
                    Arc::clone(&job_memory_emit_ctx),
                )
            })
        } else {
            None
        };

        let config = PtyConfig {
            cols,
            rows,
            cwd: pty_cwd,
            command: pty_command,
            args: pty_args,
            env: env_vars,
            env_remove,
            resource_policy,
            on_job_memory_notify,
        };

        scope.stage(Some(&session_id), "launch.command.final", "ok");
        self.ensure_launch_active(launch_id, "launch.pty.begin")?;
        scope.stage(Some(&session_id), "launch.pty.begin", "started");
        // 流控模式随进程来源一起决定（SSH 不 park，见 `session_spawn_source`）。
        let (spawn_result, flow) = self.spawn_session_process(
            &scope,
            &session_id,
            ssh_remote_command.as_ref(),
            config,
            &command_for_log,
            &cwd_for_log,
        )?;
        if history.is_some() && launch_id.is_some() {
            let snapshot = launch_snapshot::capture(&inputs, &command_for_log);
            resume_launcher::record(history, &scope, &session_id, command_for_log, snapshot);
        }
        let mut pending_wsl_pi_state_cleanup =
            PendingWslManagedPiStateCleanup::new(managed_wsl_pi_state_cleanup.clone());
        if let Err(error) = self.ensure_launch_active(launch_id, "launch.pty.spawned") {
            let _ = spawn_result.process.kill();
            wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), &session_id);
            return Err(error);
        }
        // 会话期间所有事件/记录统一用解析后的发行版（见 resolved_wsl_distro 注释）。
        let effective_wsl_distro =
            resolved_wsl_distro.or_else(|| wsl.and_then(|w| w.distro.clone()));
        if let Some(issued) = issued_session_id.as_deref() {
            Self::announce_issued_session_id(
                &scope,
                &emitter,
                &session_id,
                issued,
                effective_wsl_distro.as_deref(),
            );
        }
        self.record_launch_policy(
            &session_id,
            &resource_policy,
            spawn_result.policy_outcome.as_ref(),
            wsl_scope_outcome.as_ref(),
            wsl_scope_summary,
        );

        let process = spawn_result.process;
        let mut launch_guard =
            launch_threads::LaunchThreadGuard::new(self, &session_id, process.clone());
        // Unstarted reader/writer handles must drop before the guard closes ConPTY.
        let reader = spawn_result.reader;
        let writer = spawn_result.writer;
        let writer_tx = spawn_terminal_writer(session_id.clone(), writer)
            .map_err(|error| launch_threads::spawn_error("writer", error))?;

        // 状态追踪
        let io = self.new_session_io(&session_id, cols, rows, flow);
        let _ = job_memory_emit_ctx.set(JobMemoryEmitContext {
            status: Arc::clone(&io.meta.status),
            pid: process.pid(),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: effective_wsl_distro.clone(),
        });
        // 保存会话
        let mut register = || -> Result<()> {
            let io = io.clone();
            self.insert_launched_session(
                launch_id,
                &session_id,
                io.host
                    .into_host_session(Arc::clone(&process), writer_tx.clone()),
                SessionMeta {
                    launch_id: launch_id.map(str::to_string),
                    project_path: project_path.to_string(),
                    runtime_kind: runtime_kind.to_string(),
                    wsl_distro: effective_wsl_distro.clone(),
                    cli_tool,
                    status: io.meta.status,
                    hook_updated_at: io.meta.hook_updated_at,
                    paste_ready: io.meta.paste_ready,
                    managed_pi_state_cleanup: managed_pi_state_cleanup.clone(),
                    managed_wsl_pi_state_cleanup: managed_wsl_pi_state_cleanup.clone(),
                },
            )?;
            pending_pi_managed_state_cleanup.disarm();
            pending_wsl_pi_state_cleanup.disarm();
            Ok(())
        };
        let registered = match publisher {
            Some(publish) => publish(&session_id, &mut register),
            None => register(),
        };
        if let Err(error) = registered {
            if let Ok(mut tables) = self.lock_session_tables() {
                tables.remove(&session_id);
            }
            if let Some(cleanup) = managed_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            if let Some(cleanup) = managed_wsl_pi_state_cleanup.as_ref() {
                cleanup.cleanup();
            }
            // No reader/wait owner has started yet. Roll back this unpublished child only.
            // The launch guard kills and reaps this child without allocating another thread.
            drop(reader);
            return Err(error);
        }
        scope.stage(Some(&session_id), "launch.session.registered", "ok");
        // 会话已登记：之后由会话退出 / 关闭撤网关路由。
        redact_route.disarm();

        self.start_session_threads(
            &scope,
            SpawnedSession {
                session_id: session_id.clone(),
                emitter,
                host: SpawnedHost {
                    process,
                    reader,
                    writer_tx,
                    io: io.host,
                },
                meta: SpawnedMeta {
                    issued_session_id,
                    io: io.meta,
                    notifier,
                    wsl_distro: effective_wsl_distro,
                    ssh_auth_runtime,
                    launch_started_at,
                    wsl_rollout_cwd,
                    login_account_dir,
                    resume_diag,
                    pi_state_cleanup: managed_pi_state_cleanup,
                    wsl_pi_state_cleanup: managed_wsl_pi_state_cleanup,
                },
            },
        )?;
        launch_guard.disarm();

        scope.stage(Some(&session_id), "launch.ready", "ok");
        info!(session_id = %session_id, project = %project_path, launch_claude, "Terminal session created");
        Ok(create_session_outcome(session_id, false, &provider_plan))
    }
}
