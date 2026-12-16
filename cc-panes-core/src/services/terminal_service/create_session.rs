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
        let is_ssh = ssh.is_some();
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
        let profile_provider_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.provider_id.as_deref());
        let profile_model_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.model_id.as_deref());
        // adapter_options 合并：profile 打底，request 覆盖同名键（per-launch 覆盖）
        let mut adapter_options = resolved_profile
            .as_ref()
            .map(|profile| profile.adapter_options.clone())
            .unwrap_or_default();
        if let Some(request_options) = request_adapter_options {
            for (key, value) in request_options {
                adapter_options.insert(key.clone(), value.clone());
            }
        }
        // `[performance]` 一次读齐：Codex 轻量开关经 adapter options 下发（profile /
        // request 显式给了同名键则尊重），并行度环境在后面 spawn 前注入。
        let performance_settings = self.settings_service.get_settings().performance;
        if cli_tool == CliTool::Codex {
            adapter_options
                .entry(cc_cli_adapters::CODEX_LIGHTWEIGHT_OPTION.to_string())
                .or_insert(serde_json::Value::Bool(
                    performance_settings.codex_lightweight_enabled,
                ));
            adapter_options
                .entry(cc_cli_adapters::CODEX_LOW_SPEC_OPTION.to_string())
                .or_insert(serde_json::Value::Bool(
                    performance_settings.codex_low_spec_mode,
                ));
        }
        if cli_tool == CliTool::Pi
            && PiAdapterOptions::from_adapter_options(&adapter_options)
                .map_err(|error| anyhow!("Invalid Pi launch options: {error}"))?
                .transport
                == PiTransport::Rpc
        {
            return Err(anyhow::Error::new(AppError::coded(
                "PI_RPC_PTY_UNSUPPORTED",
                "Pi RPC transport cannot be created as a terminal PTY session; use the Pi RPC service",
            )));
        }
        let workspace_provider_id = resolved_workspace
            .as_ref()
            .and_then(|workspace| workspace.provider_id.as_deref());
        let default_provider_id = self
            .provider_service
            .get_default_provider_id(cli_tool.as_id());
        let providers = self.provider_service.list_providers();
        let mut provider_plan = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: provider_selection,
                requested_provider_id: provider_id,
                requested_model_id: model_id,
                profile_provider_id,
                profile_model_id,
                workspace_provider_id,
                requested_account_id: provider_account_id,
                profile_account_id: resolved_profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: resolved_workspace
                    .as_ref()
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id: default_provider_id.as_deref(),
                adapter_options: Some(&adapter_options),
            },
            &providers,
            &self.cli_registry,
        )
        .map_err(anyhow::Error::new)?;
        provider_plan.apply_model_adapter_defaults(&mut adapter_options);
        if let Some(model_id) = provider_plan.model_id.as_ref() {
            adapter_options.insert(
                "__ccpanesModelId".to_string(),
                serde_json::Value::String(model_id.clone()),
            );
        } else {
            adapter_options.remove("__ccpanesModelId");
        }
        if let Some(note) = adapt_plan_for_runtime(
            &mut provider_plan,
            runtime,
            cli_tool,
            provider_account_id.is_some_and(|id| !id.trim().is_empty()),
        ) {
            info!(
                cli_tool = cli_tool.as_id(),
                runtime = runtime_kind,
                "{note}"
            );
        }
        validate_provider_runtime(&provider_plan, runtime, cli_tool).map_err(anyhow::Error::new)?;
        // 从 Magpie 路由组 / cc-switch 代理导入的供应商：本机会话先探网关端口，没在跑就明确报错。
        crate::services::relay_gateway_probe::ensure_relay_gateway_reachable(
            &provider_plan,
            runtime,
        )
        .map_err(anyhow::Error::new)?;
        info!(
            cli_tool = cli_tool.as_id(),
            runtime = runtime_kind,
            mode = ?provider_plan.mode,
            source = ?provider_plan.source,
            provider_id = provider_plan
                .provider
                .as_ref()
                .map(|provider| provider.id.as_str())
                .unwrap_or("<native>"),
            account_id = provider_plan.account_id.as_deref().unwrap_or("<none>"),
            "resolved launch provider"
        );
        let mut env_vars = self.settings_service.get_proxy_env_vars();
        // 统一入口：供应商 + 账号 + 目标 CLI → 环境变量。密钥在这里读出，只进本次启动。
        let mut provider_launch_env = self.resolve_provider_launch_env(&provider_plan, cli_tool)?;
        // docs/117：脱敏网关。开关开着且这次该走网关时改写上游地址；网关不可用直接报错拒绝启动。
        // 出站代理按子进程最终环境解析（设置 → runner extra_env → 供应商 / 账号），先合并再取。
        let gateway_proxy_env =
            redact_gateway_launch::gateway_proxy_env(&env_vars, extra_env, &provider_launch_env);
        let mut redact_route = self.route_through_redact_gateway(
            &provider_plan,
            cli_tool,
            runtime == LaunchRuntime::Local,
            &gateway_proxy_env,
            &mut provider_launch_env,
        )?;
        let mut provider_vars = provider_launch_env.env_map();
        let mut provider_custom_vars = provider_launch_env.custom_env_map();
        let provider = provider_plan
            .provider
            .clone()
            .map(|provider| to_cli_provider(provider, &provider_launch_env));
        let provider_conflict_env_remove = if provider_plan.mode == ProviderMode::Managed {
            managed_provider_conflict_env_keys(cli_tool)
                .iter()
                .map(|key| (*key).to_string())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        // 会话用了登录账号：账号目录就是这次的 CLI 主目录。WSL / SSH 在上面的
        // `validate_provider_runtime` 已被拒绝，走到这里的一定是本机会话。
        let login_account_dir: Option<PathBuf> = provider
            .as_ref()
            .and_then(|provider| provider.config_dir.as_deref())
            .map(PathBuf::from)
            .filter(|dir| !dir.is_file());
        if let Some(dir) = login_account_dir.as_deref() {
            // 默认目录里后来才出现的设置 / 技能 / 指令文件补链接进来（只动 CC-Panes 自己建的目录）。
            crate::services::LoginAccountService::for_provider_service(
                self.provider_service.clone(),
            )
            .refresh_links_for_launch(cli_tool.as_id(), &dir.to_string_lossy());
        }
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.provider.resolved",
            "ok",
        );
        let effective_skip_mcp =
            LaunchProfileService::should_skip_mcp_for_profile(resolved_profile.as_ref(), skip_mcp);
        // 启动档 include_ccpanes_mcp=false 只关 ccpanes 自身（docs/110 批 0），共享与工作空间层
        // 照常注入。WSL 仍走旧语义（关 ccpanes = 全关），批 4 改走 adapter 后再拆。
        let effective_skip_ccpanes_mcp = effective_skip_mcp
            || LaunchProfileService::should_skip_ccpanes_mcp_for_profile(resolved_profile.as_ref());
        let wsl_skip_mcp = effective_skip_ccpanes_mcp;
        let injection_profile = self.cli_registry.injection_profile(cli_tool.as_id());
        // daemon 模式下 create_session 跑在 daemon 进程里，`set_sidecar_resource_dir` 只有 app
        // 侧调用；app 经创建请求的 `sidecarResourceDir` 把资源目录带过来（docs/110 批 1），
        // 旧 app 不带时仍由 `ctl_binary_candidates` 的 exe 同目录候选兜底（有测试钉着）。
        let sidecar_resource_dir = self.effective_sidecar_resource_dir();
        if !is_ssh && !effective_skip_ccpanes_mcp && injection_profile.mcp.ctl_proxy {
            // 写共享文件的 CLI（ccpanes 通道 = StdioProxy / ProjectFile 且声明可走代理：jcode、
            // kimi、antigravity、gemini）必须走 ctl 代理——代理从各会话继承的环境变量拿实例与
            // launchId，共享文件里不落身份也不落 token（docs/104、docs/110 批 2）。force 不受
            // CCPANES_MCP_PROXY 灰度开关约束；ctl 缺失只降级（adapter 退回 HTTP 或不注入），绝不
            // 阻断开终端。其余维持灰度 + 错误上抛的原语义。
            // antigravity 的全局文件（UserFile）同理：所有 agy 会话共享，必须走代理。
            let force_proxy = matches!(
                injection_profile.mcp.ccpanes,
                cc_cli_adapters::McpChannel::StdioProxy
                    | cc_cli_adapters::McpChannel::ProjectFile
                    | cc_cli_adapters::McpChannel::UserFile
            );
            let injected = super::super::ctl_sidecar::inject_mcp_proxy_options(
                &mut adapter_options,
                sidecar_resource_dir.as_deref(),
                force_proxy,
            );
            match injected {
                Ok(Some(binary)) => info!(
                    cli_tool = cli_tool.as_id(),
                    binary = %binary.display(),
                    "create_session: cc-panes-ctl MCP proxy enabled"
                ),
                Ok(None) => {}
                Err(error) if force_proxy => warn!(
                    cli_tool = cli_tool.as_id(),
                    %error,
                    "create_session: ctl MCP proxy unavailable; ccpanes builtin MCP will not reach this CLI"
                ),
                Err(error) => return Err(error),
            }
        }
        let shared_mcp_service = self.shared_mcp_service.read().clone();
        // daemon 进程不经手配置修改，内存里的副本可能是旧的；远程 MCP 的请求头只存在文件里
        let shared_mcp_config = shared_mcp_service
            .as_ref()
            .map(|svc| svc.load_config())
            .unwrap_or_default();
        let effective_shared_mcp_urls = retain_supported_remote_mcp(
            self.resolve_effective_shared_mcp_urls(
                shared_mcp_service.as_deref(),
                launch_profile_id,
                resolved_workspace.as_ref(),
                cli_tool,
                runtime_kind,
                effective_skip_mcp,
            ),
            &shared_mcp_config,
            &injection_profile,
            runtime_kind,
        );
        log_launch_stage(
            launch_id,
            None,
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.mcp.resolved",
            "ok",
        );
        // Workspace + project-overlay MCP servers (docs/98). Local sessions get everything;
        // WSL only gets HTTP entries (stdio commands in mcp.json are written for this machine,
        // not for the guest); SSH gets none.
        let workspace_mcp_servers = if ssh.is_none() && !effective_skip_mcp {
            let mcp_layers = crate::services::McpConfigService::with_paths(self.app_paths.clone());
            let mut effective = mcp_layers.effective_servers(
                resolved_workspace
                    .as_ref()
                    .map(|w| w.name.as_str())
                    .or(workspace_name),
                project_path,
            );
            if wsl.is_some() {
                let before = effective.len();
                effective.retain(|server| server.config.is_http());
                if effective.len() != before {
                    info!(
                        skipped = before - effective.len(),
                        "create_session: stdio workspace/project MCP servers are not injected into WSL"
                    );
                }
            }
            crate::services::effective_servers_to_json(&effective)
        } else {
            Default::default()
        };
        let workspace_mcp_server_names = workspace_mcp_servers.keys().cloned().collect::<Vec<_>>();
        // 只认 stdio 的 CLI（jcode）需要共享服务器的源命令而非 HTTP 桥 URL（docs/104）
        let shared_mcp_stdio =
            shared_mcp_stdio_specs(&effective_shared_mcp_urls, &shared_mcp_config);
        let shared_mcp_remote =
            shared_mcp_remote_specs(&effective_shared_mcp_urls, &shared_mcp_config);
        let allowed_mcp_server_ids = allowed_mcp_server_ids_for_profile(
            resolved_profile.as_ref(),
            &shared_mcp_config,
            &workspace_mcp_server_names,
        );
        let disable_unlisted_mcp_servers = launch_profile_isolates_mcp(resolved_profile.as_ref());
        let selected_mcp_config_toml =
            selected_shared_mcp_config_toml_for_codex(&allowed_mcp_server_ids, &shared_mcp_config);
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
        // 方案 A：显式选中的启动配置因 CLI/运行环境不匹配被静默丢弃时，不再无声回落——
        // 记录 warn 并向前端广播提示，避免 YOLO 等 profile 级设置无声失效。
        if let Some(diagnostic) = profile_diagnostic.as_ref() {
            warn!(
                requested_profile = %diagnostic.requested_profile_name,
                cli = cli_tool.as_id(),
                runtime = runtime_kind,
                cli_mismatch = diagnostic.cli_mismatch,
                runtime_mismatch = diagnostic.runtime_mismatch,
                used_profile = diagnostic.used_profile_name.as_deref().unwrap_or("<none>"),
                "所选启动配置不适用于当前 CLI/运行环境，已回落到默认配置（YOLO 等 profile 级设置可能未生效）"
            );
            if let Some(emitter) = self.emitter.read().as_ref() {
                let _ = emitter.emit(
                    EV::TERMINAL_LAUNCH_WARNING,
                    serde_json::json!({
                        "kind": "profileMismatch",
                        "launchId": launch_id,
                        "projectPath": project_path,
                        "cliTool": cli_tool.as_id(),
                        "runtimeKind": runtime_kind,
                        "requestedProfileId": diagnostic.requested_profile_id,
                        "requestedProfileName": diagnostic.requested_profile_name,
                        "cliMismatch": diagnostic.cli_mismatch,
                        "runtimeMismatch": diagnostic.runtime_mismatch,
                        "usedProfileId": diagnostic.used_profile_id,
                        "usedProfileName": diagnostic.used_profile_name,
                        "yoloEffective": effective_yolo_mode,
                    }),
                );
            }
        }
        let library_skill_mount =
            self.library_skill_mount(cli_tool, runtime_kind, resolved_profile.as_ref());
        let mounted_library_ids = library_skill_mount
            .as_ref()
            .map(|mount| mount.mounted_ids.clone())
            .unwrap_or_default();
        let profile_skill_prompt = self.launch_profile_service.read().as_ref().and_then(|svc| {
            svc.session_skill_prompt_for_profile_with_mounted(
                resolved_profile.as_ref(),
                &mounted_library_ids,
            )
        });
        let portable_bundled_skill_prompt = self.portable_bundled_skill_prompt(
            cli_tool,
            runtime_kind,
            resolved_profile.as_ref(),
            !effective_skip_ccpanes_mcp,
        );
        let workspace_skill_prompt = match workspace_skill_name {
            Some(name)
                if uses_portable_skill_session_prompt_fallback(
                    &self.cli_registry,
                    cli_tool,
                    runtime_kind,
                ) =>
            {
                let skills = workspace_skill_service.read_all(name).unwrap_or_default();
                workspace_skill_session_prompt(resolved_profile.as_ref(), &skills)
            }
            _ => None,
        };
        let launch_append_system_prompt = merge_session_prompts([
            append_system_prompt.map(str::to_string),
            portable_bundled_skill_prompt,
            workspace_skill_prompt,
            profile_skill_prompt.clone(),
        ]);
        if let Some(extra_env) = extra_env {
            for (key, value) in extra_env {
                if Self::is_valid_env_key(key) {
                    env_vars.insert(key.clone(), value.clone());
                } else {
                    warn!("Skipping runner env var with invalid key: {}", key);
                }
            }
        }
        if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
            && provider_plan.mode == ProviderMode::Managed
        {
            Self::clear_managed_pi_environment(&mut env_vars, cli_tool);
        }
        // Managed Provider is authoritative for this launch. The Pi family
        // rebuilds its provider environment in the adapter because its
        // documented variables differ from the generic Provider map (for
        // example OPENAI_API_KEY vs CODEX_API_KEY); injecting both would leave
        // unrelated credentials in the child process.
        if !matches!(cli_tool, CliTool::Pi | CliTool::Omp) {
            env_vars.extend(provider_vars.clone());
        }
        if redact_route.is_routed() {
            redact_gateway_launch::ensure_loopback_no_proxy(
                &mut env_vars,
                &mut provider_vars,
                &mut provider_custom_vars,
            );
        }
        let emitter = self.emitter.read().clone().ok_or_else(|| {
            anyhow!("TerminalService not initialized: emitter not set (call set_emitter first)")
        })?;
        let notifier = self.notifier.read().clone().ok_or_else(|| {
            anyhow!("TerminalService not initialized: notifier not set (call set_notifier first)")
        })?;
        let settings_service = self.settings_service.clone();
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
        let mut managed_wsl_pi_state_cleanup: Option<WslManagedPiStateCleanup> = None;
        // 新会话由 CC-Panes 发号（如 claude/grok 的 --session-id），启动前即确定 resume id。
        // 是否支持发号由 adapter 能力声明决定；resume 场景复用原 id，无需发号；
        // 不支持发号的 CLI（如 codex）走各自的捕获通道。
        let issued_session_id =
            Self::should_issue_session_id(&self.cli_registry, cli_tool, runtime_kind, resume_id)
                .then(|| Uuid::new_v4().to_string());

        // 注入终端环境变量（macOS Release .app 从 Finder 启动时不继承终端环境）
        crate::utils::ensure_cli_color_env(&mut env_vars);
        // GUI 应用不继承 shell locale（macOS 从 Finder/Dock 启动即如此），不补的话
        // 整条会话跑在 LC_CTYPE=C 下，多字节文本的字符数与显示宽度都会算错。
        // 已经是 UTF-8 则不动——判据与 WSL Codex 那条路径一致。
        crate::utils::ensure_utf8_locale(&mut env_vars);
        // 并行度环境（docs/107 P2）：CARGO_BUILD_JOBS / MAKEFLAGS / … / RIPGREP_CONFIG_PATH。
        // 用户进程环境或启动档里已有的键不覆盖；SSH 不带路径键（远端没有 rgrc）。
        // 实际写入的键记下来，WSL 分支据此追加 WSLENV 条目。
        let perf_env_runtime = if ssh.is_some() {
            crate::utils::PerfEnvRuntime::Ssh
        } else if wsl.is_some() {
            crate::utils::PerfEnvRuntime::Wsl
        } else {
            crate::utils::PerfEnvRuntime::Local
        };
        let perf_env_plan = crate::utils::build_perf_env(
            &performance_settings,
            crate::models::performance_settings::logical_cores(),
            self.app_paths.data_dir(),
            perf_env_runtime,
        );
        let perf_env_applied_keys = crate::utils::apply_perf_env(&mut env_vars, &perf_env_plan);
        env_vars.insert("CC_PANES_PTY_SESSION_ID".to_string(), session_id.clone());
        if let Some(workspace_snapshot_id) = workspace_snapshot_id {
            env_vars.insert(
                "CC_PANES_WORKSPACE_SNAPSHOT_ID".to_string(),
                workspace_snapshot_id.to_string(),
            );
        }
        if let Some(launch_id) = launch_id {
            env_vars.insert("CC_PANES_LAUNCH_ID".to_string(), launch_id.to_string());
        }
        env_vars.insert(
            "CC_PANES_CLI_TOOL".to_string(),
            cli_tool.as_id().to_string(),
        );
        env_vars.insert(
            "CC_PANES_RUNTIME_KIND".to_string(),
            runtime_kind.to_string(),
        );
        if let Some(prompt) = profile_skill_prompt.as_ref() {
            env_vars.insert("CC_PANES_LAUNCH_PROFILE_SKILLS".to_string(), prompt.clone());
        }
        if let Some(wsl) = wsl {
            if let Some(distro) = wsl
                .distro
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                env_vars.insert("CC_PANES_WSL_DISTRO".to_string(), distro.to_string());
            }
        }

        // 让会话内的人与 AI 直接够得到 cc-panes-ctl（orchestrator 死时仍可经 daemon
        // 接管会话）。只写这一个绝对路径变量，**不碰 PATH**——原因见
        // ctl_sidecar::session_ctl_env_value 的文档注释。
        if let Some(ctl_path) = super::super::ctl_sidecar::session_ctl_env_value(
            sidecar_resource_dir.as_deref(),
            is_ssh,
        ) {
            env_vars.insert(
                super::super::ctl_sidecar::SESSION_CTL_ENV_KEY.to_string(),
                ctl_path,
            );
        }

        if wsl.is_some() {
            match super::super::ctl_sidecar::materialize_wsl_runner(self.app_paths.data_dir()) {
                Ok(path) => {
                    env_vars.insert("CC_PANES_RUN".into(), path.to_string_lossy().into_owned());
                }
                Err(error) => warn!(%error, "failed to materialize native WSL heavy runner"),
            }
        }

        // 数据目录下发（SSH 不下发；WSL 进 WSLENV 带 /p）。
        apply_session_data_dir_env(&mut env_vars, self.app_paths.data_dir(), perf_env_runtime);

        // 解析 Shell 配置
        let shell_id = self.settings_service.get_settings().terminal.shell.clone();

        env_vars.insert(
            "CC_PANES_PROJECT_PATH".to_string(),
            project_path.to_string(),
        );
        let canonical_workspace_name = resolved_workspace
            .as_ref()
            .map(|w| w.name.as_str())
            .or(workspace_name);
        if let Some(name) = canonical_workspace_name {
            if !name.trim().is_empty() {
                env_vars.insert("CC_PANES_WORKSPACE_NAME".to_string(), name.to_string());
                // plan 归档落工作空间层（docs/98 第三批）。SSH 远端看不到本机数据目录，不下发；
                // WSL 经 WSLENV `/p` 翻成 /mnt/... 路径。
                if !is_ssh {
                    env_vars.insert(
                        "CC_PANES_PLANS_DIR".to_string(),
                        self.app_paths
                            .workspace_plans_dir(name)
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        // workspace 根路径（用于 plan-as-memory 钩子的分级归档）。默认工作空间的 path 就是
        // 数据目录——不暴露给 hook，否则 plan 归档会写进 ~/.cc-panes/.ccpanes/（docs/98）。
        if let Some(ws_path) = resolved_workspace
            .as_ref()
            .and_then(|w| w.path.as_deref())
            .filter(|p| !p.trim().is_empty())
            .filter(|p| !Path::new(p).starts_with(self.app_paths.data_dir()))
        {
            env_vars.insert("CC_PANES_WORKSPACE_PATH".to_string(), ws_path.to_string());
        }

        let orchestrator_info_for_launch = if is_ssh {
            None
        } else {
            self.healthy_orchestrator_info()
        };

        // 注入 Orchestrator API 信息到所有 PTY 会话（仅本地模式）
        if let Some(info) = orchestrator_info_for_launch.as_ref() {
            env_vars.insert("CC_PANES_API_PORT".to_string(), info.port.to_string());
            env_vars.insert("CC_PANES_API_TOKEN".to_string(), info.token.clone());
            env_vars.insert(
                "CC_PANES_API_BASE_URL".to_string(),
                format!("http://127.0.0.1:{}", info.port),
            );
        }

        // WSL 透传：把 CC_PANES_* env 通过 WSLENV 暴露给 WSL 子进程
        // （Windows env 默认不进 WSL，必须列出 key；纯字符串用裸 key 即可，无需 /p。
        // 例外是 CC_PANES_CTL —— 它是**路径**，必须带 /p 才会被翻成 /mnt/... 形式）
        if wsl.is_some() {
            let mut wsl_keys: Vec<&str> = vec![
                "CC_PANES_CLI_TOOL",
                "CC_PANES_PROJECT_PATH",
                "CC_PANES_PTY_SESSION_ID",
                "CC_PANES_RUNTIME_KIND",
                "CC_PANES_WORKSPACE_NAME",
            ];
            if env_vars.contains_key("CC_PANES_WORKSPACE_PATH") {
                wsl_keys.push("CC_PANES_WORKSPACE_PATH");
            }
            if env_vars.contains_key("CC_PANES_PLANS_DIR") {
                wsl_keys.push("CC_PANES_PLANS_DIR/p");
            }
            if env_vars.contains_key("CC_PANES_API_TOKEN") {
                wsl_keys.extend([
                    "CC_PANES_API_BASE_URL",
                    "CC_PANES_API_PORT",
                    "CC_PANES_API_TOKEN",
                ]);
            }
            if env_vars.contains_key("CC_PANES_LAUNCH_ID") {
                wsl_keys.push("CC_PANES_LAUNCH_ID");
            }
            if env_vars.contains_key("CC_PANES_TASK_BINDING_ID") {
                wsl_keys.push("CC_PANES_TASK_BINDING_ID");
            }
            if env_vars.contains_key("CC_PANES_DISPATCH_TASK_ID") {
                wsl_keys.push("CC_PANES_DISPATCH_TASK_ID");
            }
            if env_vars.contains_key("CC_PANES_WORKSPACE_SNAPSHOT_ID") {
                wsl_keys.push("CC_PANES_WORKSPACE_SNAPSHOT_ID");
            }
            if env_vars.contains_key(super::super::ctl_sidecar::SESSION_CTL_ENV_KEY) {
                // /p = 路径翻译。WSL 内敲 `"$CC_PANES_CTL" status` 即可（走 interop
                // 跑 Windows 那份 exe，它的 127.0.0.1 正好是服务在听的那个）。
                wsl_keys.push("CC_PANES_CTL/p");
            }
            if env_vars.contains_key("CC_PANES_RUN") {
                wsl_keys.push("CC_PANES_RUN/p");
            }
            let mut wsl_entries = wsl_keys
                .iter()
                .map(|key| key.to_string())
                .collect::<Vec<_>>();
            // 并行度键：纯数值裸 key；RIPGREP_CONFIG_PATH 是宿主路径，/p 让 WSL 翻成 /mnt/...
            wsl_entries.extend(crate::utils::perf_env::wslenv_entries(
                &perf_env_applied_keys,
            ));
            let injected = wsl_entries.join(":");
            let merged = match env_vars.get("WSLENV") {
                Some(existing) if !existing.is_empty() => {
                    format!("{}:{}", existing, injected)
                }
                _ => injected,
            };
            env_vars.insert("WSLENV".to_string(), merged);
        }

        // 三分支汇合后 cwd 一律是「项目/工作空间的 Windows 路径」，光看 cwd 分不出启动形态，
        // 后面 Windows Codex 的 PowerShell bootstrap 要靠这个标志把 WSL/SSH 排除掉。
        #[cfg(windows)]
        let is_local_launch = ssh.is_none() && wsl.is_none();

        // SSH 模式 vs 本地模式分支
        let mut wsl_rollout_cwd = None;
        // W6：WSL 配额（systemd scope / nice）的结果，spawn 后覆盖 wsl.exe 那个 Job 的结果。
        let mut wsl_scope_outcome: Option<PolicyOutcome> = None;
        // W6：Applied 时实际下发的配额摘要（`CPUWeight=20, MemoryHigh=25%`），进 reason。
        let mut wsl_scope_summary: Option<String> = None;
        // 实际启动所用的发行版：请求里 `wsl.distro` 为空时回退默认发行版，解析结果只在
        // resolve_wsl_launch 里。此前所有事件/记录都直接取请求值，默认发行版启动的
        // launch_history.wsl_distro 与 status 事件的 wslDistro 恒为 null。
        let mut resolved_wsl_distro: Option<String> = None;
        let (cwd, command, args, env_remove, ssh_remote_command) = if let Some(ssh_info) = ssh {
            // 新连接走应用内 SSH2 channel；旧配置缺少认证元数据时保留系统 ssh 回退。
            // 跳过 MCP 注入、Orchestrator 信息注入；续接、初始 prompt 等也没有接到 SSH（下面逐个上报）
            let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
            let mut remote_launch = ssh_info.clone();
            if let Some(cwd) = launch_cwd {
                anyhow::ensure!(
                    cwd.starts_with('/') || cwd == "~" || cwd.starts_with("~/"),
                    "SSH launch cwd must be absolute"
                );
                remote_launch.remote_path = cwd.to_string();
            }
            let embedded = self
                .ssh_connection_service
                .can_use_embedded_terminal(ssh_info);
            // 系统 ssh 回退只能把凭证拼进命令行（本机 ssh 进程参数 + 远端 shell argv 都可见），
            // 托管供应商在这条路上一律拒绝；应用内 SSH2 通道走带外文件，安全放行。
            if !embedded && provider_plan.mode == ProviderMode::Managed {
                return Err(anyhow::Error::new(AppError::coded(
                    "PROVIDER_SSH_MANAGED_UNSAFE",
                    "Managed providers over SSH need the built-in SSH connection; this machine falls back to the system ssh, which would expose credentials in process arguments. Re-save the SSH machine with its authentication method to enable the built-in connection.",
                )));
            }
            let adapter = match cli_tool {
                CliTool::None => None,
                _ => Some(
                    self.cli_registry
                        .get(cli_tool.as_id())
                        .ok_or_else(|| anyhow!("Unknown CLI tool: {}", cli_tool.as_id()))?
                        .as_ref(),
                ),
            };
            if adapter.is_some() {
                let requested = LaunchArgsInput {
                    resume_id,
                    append_system_prompt: launch_append_system_prompt.as_deref(),
                    initial_prompt,
                    ..LaunchArgsInput::new(
                        launch_args::LaunchRuntime::Ssh,
                        &remote_launch.remote_path,
                        &adapter_options,
                    )
                };
                let dropped = requested.dropped(SSH_UNFORWARDED_OPTIONS);
                if !dropped.is_empty() {
                    warn!(
                        session_id = %session_id,
                        cli_tool = cli_tool.as_id(),
                        ?dropped,
                        "create_session: these launch options are not forwarded over SSH"
                    );
                }
            }
            let (remote_command, ssh_secret_env) = Self::build_ssh_remote_command(
                &session_id,
                &remote_launch,
                adapter,
                &provider_vars,
                provider.as_ref(),
                effective_yolo_mode,
                &env_vars,
                embedded,
                &adapter_options,
            )?;
            let (cmd, cmd_args) = if embedded {
                (
                    format!("ssh2://{}:{}", ssh_info.host, ssh_info.port),
                    Vec::new(),
                )
            } else {
                self.build_ssh_command(ssh_info, &remote_command)?
            };
            info!(
                session_id = %session_id,
                host = %ssh_info.host,
                remote_path = %ssh_info.remote_path,
                cli_tool = ?cli_tool,
                embedded,
                "create_session: SSH mode"
            );
            (
                home,
                cmd,
                cmd_args,
                vec![],
                embedded.then_some((remote_command, ssh_secret_env)),
            )
        } else if let Some(wsl_info) = wsl {
            let cwd = match workspace_path {
                Some(ws_path) => PathBuf::from(ws_path),
                None => PathBuf::from(project_path),
            };
            let cli_tool_id = cli_tool.as_id();
            let mut env_remove = WSL_PROXY_ENV_KEYS
                .iter()
                .map(|key| key.to_string())
                .collect::<Vec<_>>();
            if provider_plan.mode == ProviderMode::Managed {
                env_remove.extend(provider_conflict_env_remove.iter().cloned());
                env_remove.sort();
                env_remove.dedup();
            }
            strip_wsl_proxy_env_vars(&mut env_vars);
            let mut resolved_wsl = self.resolve_wsl_launch(wsl_info, &session_id)?;
            wsl_scope_outcome = resolved_wsl.scope_outcome.clone();
            wsl_scope_summary = resolved_wsl.scope_summary.clone();
            resolved_wsl_distro = Some(resolved_wsl.distro.clone());
            // hook 的 session-started 上报从这个变量取 wslDistro；上面按请求值写入的
            // 那份在默认发行版时根本没写，这里用解析结果覆盖/补上。
            env_vars.insert(
                "CC_PANES_WSL_DISTRO".to_string(),
                resolved_wsl.distro.clone(),
            );
            if let Some(cwd) = launch_cwd {
                self.apply_wsl_launch_cwd(&mut resolved_wsl, cwd)?;
                wsl_rollout_cwd = resolved_wsl.launch_cwd.clone();
            }
            let wsl_mcp_proxy_enabled = !wsl_skip_mcp
                && cc_cli_adapters::mcp_proxy_invocation_from_options(
                    &adapter_options,
                    self.app_paths.data_dir(),
                    launch_id,
                )
                .is_some();
            if wsl_mcp_proxy_enabled {
                wsl_mcp_proxy::configure_interop_command(
                    &mut adapter_options,
                    &resolved_wsl.wsl_path,
                    &resolved_wsl.distro,
                )?;
            }

            // agy 的项目 hooks 只在本机生效（每会话 staging 经 `--add-dir` 交给 agy，WSL 启动不经
            // adapter）：不往 WSL 目录写缓存，免得留下卸载清理找不到的文件。
            if cli_tool_id != "none" && cli_tool != CliTool::Antigravity {
                let hooks_project_path = workspace_path.unwrap_or(project_path);
                let launch_hooks_path = resolved_wsl.launch_cwd_host_path();
                if sync_project_hooks {
                    let hook_sync_result = self.sync_wsl_project_hooks_with_timeout(
                        cli_tool,
                        hooks_project_path,
                        launch_hooks_path.as_deref(),
                        project_path,
                    );

                    if let Err(error) = hook_sync_result {
                        warn!(
                            session_id = %session_id,
                            cli_tool = cli_tool_id,
                            project_path = hooks_project_path,
                            error = %error,
                            "create_session: failed to sync project hooks before WSL launch; continuing"
                        );
                    }
                } else {
                    info!(
                        session_id = %session_id,
                        cli_tool = cli_tool_id,
                        project_path = hooks_project_path,
                        "create_session: launch profile disabled WSL project skill hook sync"
                    );
                }
            }

            if matches!(
                cli_tool,
                CliTool::Codex | CliTool::Claude | CliTool::Opencode
            ) && !wsl_skip_mcp
            {
                if let Some(port_value) = env_vars.get("CC_PANES_API_PORT") {
                    match port_value.parse::<u16>() {
                        Ok(port) => match self.resolve_reachable_wsl_windows_host(
                            &resolved_wsl.wsl_path,
                            &resolved_wsl.distro,
                            port,
                        ) {
                            Ok(host) => {
                                resolved_wsl.windows_host = Some(host.clone());
                                if let Some(port_value) = env_vars.get("CC_PANES_API_PORT") {
                                    env_vars.insert(
                                        "CC_PANES_API_BASE_URL".to_string(),
                                        format!("http://{}:{}", host, port_value),
                                    );
                                }
                            }
                            Err(error) => {
                                warn!(
                                    distro = %resolved_wsl.distro,
                                    port = %port,
                                    error = %error,
                                    "create_session: failed to resolve reachable Windows host for WSL MCP injection; continuing without MCP"
                                );
                            }
                        },
                        Err(error) => {
                            warn!(
                                port_value = %port_value,
                                error = %error,
                                "create_session: invalid orchestrator port for WSL MCP injection; continuing without MCP"
                            );
                        }
                    }
                }
            }

            // 工作空间层里能进 WSL 的部分：HTTP 型 MCP（按启动档 allowed 过滤）+ skill 目录（/mnt 路径）。
            let wsl_workspace_injection = wsl_codex::WslWorkspaceInjection::build(
                &workspace_mcp_servers,
                &allowed_mcp_server_ids,
                disable_unlisted_mcp_servers,
                &skill_mount_paths_for_profile(
                    resolved_profile.as_ref(),
                    &self.app_paths.builtin_skills_dir(),
                    workspace_skill_mount_root.as_deref(),
                ),
                workspace_skill_mount_root.as_deref(),
                workspace_skill_name,
            );

            if let Some(adapter) = self.cli_registry.get(cli_tool.as_id()) {
                adapter.prepare_trust(&cc_cli_adapters::TrustRequest::Wsl {
                    wsl_path: &resolved_wsl.wsl_path,
                    distro: &resolved_wsl.distro,
                    project_cwd: resolved_wsl.project_cwd(),
                    yolo_mode: effective_yolo_mode,
                });
            }

            let (cmd, cmd_args) = match cli_tool {
                CliTool::None => self.build_wsl_shell_command(&resolved_wsl)?,
                CliTool::Codex => {
                    // 收口 #7：清掉 WSL 内 ~/.codex/config.toml 残留的旧 CC-Panes ccpanes 段
                    // （本地迁移只动 Windows 侧，够不到 WSL Linux 侧这份）。best-effort。
                    if !wsl_skip_mcp {
                        cc_cli_adapters::CodexAdapter::migrate_stale_wsl_ccpanes_mcp_config(
                            &resolved_wsl.wsl_path,
                            &resolved_wsl.distro,
                        );
                    }
                    if !wsl_mcp_proxy_enabled {
                        self.ensure_wsl_codex_mcp_registered(
                            &session_id,
                            &resolved_wsl,
                            &env_vars,
                            wsl_skip_mcp,
                        )?;
                    }
                    self.build_wsl_command(
                        &resolved_wsl,
                        &session_id,
                        &env_vars,
                        &provider_vars,
                        provider.as_ref(),
                        resume_id,
                        launch_append_system_prompt.as_deref(),
                        initial_prompt,
                        wsl_skip_mcp,
                        &effective_shared_mcp_urls,
                        &allowed_mcp_server_ids,
                        disable_unlisted_mcp_servers,
                        &selected_mcp_config_toml,
                        effective_yolo_mode,
                        &adapter_options,
                        &wsl_workspace_injection,
                    )?
                }
                // 其余 CLI 走同一个 builder：可执行名与参数都由适配器给出（docs/124 launch 组），
                // 这里的三态（shell / codex 专线 / 其余）只区分 WSL 侧的前置脚本。
                CliTool::Claude
                | CliTool::Gemini
                | CliTool::Opencode
                | CliTool::Cursor
                | CliTool::Grok
                | CliTool::Pi
                | CliTool::Omp
                | CliTool::Jcode
                | CliTool::Antigravity
                | CliTool::Kiro
                | CliTool::Fx
                | CliTool::Muse
                | CliTool::Freehand
                | CliTool::Kimi => self.build_wsl_supported_cli_command(
                    &resolved_wsl,
                    cli_tool,
                    &session_id,
                    &mut env_vars,
                    &provider_vars,
                    provider.as_ref(),
                    resume_id,
                    issued_session_id.as_deref(),
                    launch_append_system_prompt.as_deref(),
                    initial_prompt,
                    wsl_skip_mcp,
                    effective_yolo_mode,
                    &adapter_options,
                    &effective_shared_mcp_urls,
                    &wsl_workspace_injection,
                )?,
            };

            if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
                && provider_plan.mode == ProviderMode::Managed
            {
                managed_wsl_pi_state_cleanup = Some(WslManagedPiStateCleanup::new(
                    &resolved_wsl,
                    &session_id,
                    Self::pi_family_managed_state_dir_name(cli_tool)
                        .expect("pi-family gate checked above"),
                ));
            }

            info!(
                session_id = %session_id,
                distro = %resolved_wsl.distro,
                remote_path = %resolved_wsl.remote_path,
                cli_tool = ?cli_tool,
                "create_session: WSL mode"
            );

            (cwd, cmd, cmd_args, env_remove, None)
        } else {
            // Only the process cwd changes; project/workspace identity and add-dir stay intact.
            let cwd = PathBuf::from(local_cwd);

            let cli_tool_id = cli_tool.as_id();

            // 命令：根据 cli_tool 分发（通过 Registry 适配器层）
            let (cmd, cmd_args, cmd_env_remove) = if cli_tool_id == "none" {
                let (c, shell_args) = resolve_shell(shell_id.as_deref());
                // 纯 shell 标签页注入 OSC 133/7 集成脚本（失败时透传）
                let (c, shell_args) = shell_integration::apply(
                    self.app_paths.data_dir(),
                    c,
                    shell_args,
                    &mut env_vars,
                );
                (c, shell_args, vec![])
            } else {
                let adapter = self
                    .cli_registry
                    .get(cli_tool_id)
                    .ok_or_else(|| anyhow!("Unknown CLI tool: {}", cli_tool_id))?;

                let hooks_project_path = workspace_path.unwrap_or(project_path);
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.project_hooks.begin",
                    "started",
                );
                let mut project_hooks_outcome = hooks_sync::HOOKS_OUTCOME_OK;
                if sync_project_hooks {
                    let result = self.sync_local_project_hooks_with_timeout(
                        hooks_project_path,
                        local_cwd,
                        cli_tool_id,
                    );
                    project_hooks_outcome = hooks_sync::hooks_outcome(&result);
                    if let Err(error) = result {
                        warn!(
                            session_id = %session_id,
                            cli_tool = cli_tool_id,
                            project_path = hooks_project_path,
                            error = %error,
                            "create_session: failed to sync project hooks before launch; continuing"
                        );
                    }
                } else {
                    info!(
                        session_id = %session_id,
                        cli_tool = cli_tool_id,
                        project_path = hooks_project_path,
                        "create_session: launch profile disabled project skill hook sync"
                    );
                }
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.project_hooks.end",
                    project_hooks_outcome,
                );

                // 自动注入 Spec prompt（仅 CLI 工具模式，且无显式 prompt/运行配置 Skill 时）
                let spec_prompt = if launch_append_system_prompt.is_none() {
                    self.generate_spec_prompt(project_path)
                } else {
                    None
                };
                let effective_prompt =
                    merge_session_prompts([launch_append_system_prompt.clone(), spec_prompt]);
                let mut local_adapter_options = adapter_options.clone();
                // 显式 launch cwd：从 cwd 读项目配置的 CLI 要把 MCP 文件写在这里
                // （CliAdapterContext::launch_dir；没有时退回工作空间 / 项目路径，与 local_cwd 同口径）。
                if let Some(cwd) = launch_cwd.map(str::trim).filter(|cwd| !cwd.is_empty()) {
                    local_adapter_options.insert(
                        cc_cli_adapters::LAUNCH_CWD_OPTION.to_string(),
                        serde_json::Value::String(cwd.to_string()),
                    );
                }
                // 每会话物化 hooks 的 CLI（agy）要知道启动前同步的结果：失败 / 跳过时启动目录里的
                // 缓存可能是旧的，不能再用。命令按本次安装的 cli-hook 路径现生成。
                if cli_tool == CliTool::Antigravity {
                    let sync_state = if !sync_project_hooks {
                        "skipped"
                    } else if project_hooks_outcome == hooks_sync::HOOKS_OUTCOME_OK {
                        "synced"
                    } else {
                        "failed"
                    };
                    local_adapter_options.insert(
                        cc_cli_adapters::PROJECT_HOOKS_SYNC_OPTION.to_string(),
                        serde_json::Value::String(sync_state.to_string()),
                    );
                    match crate::services::ProjectCliHooksService::get_hook_binary_path() {
                        Ok(path) => {
                            local_adapter_options.insert(
                                cc_cli_adapters::HOOK_BINARY_OPTION.to_string(),
                                serde_json::Value::String(path.to_string_lossy().into_owned()),
                            );
                        }
                        Err(error) => warn!(
                            session_id = %session_id,
                            %error,
                            "create_session: cc-panes-cli-hook binary not found; agy project hooks skipped"
                        ),
                    }
                }
                // 项目级 MCP 文件只准写进已登记的根：工作空间根 + 其中的项目 + 本次的项目路径
                // （默认工作空间的 path 是数据目录，不算）。
                local_adapter_options.insert(
                    cc_cli_adapters::REGISTERED_ROOTS_OPTION.to_string(),
                    serde_json::json!(registered_mcp_roots(
                        project_path,
                        resolved_workspace.as_ref(),
                        self.app_paths.data_dir(),
                    )),
                );
                if cli_tool == CliTool::Claude && provider_plan.mode == ProviderMode::Managed {
                    local_adapter_options.insert(
                        cc_cli_adapters::MANAGED_PROVIDER_ENV_OPTION.to_string(),
                        serde_json::to_value(&provider_vars)?,
                    );
                    if !provider_custom_vars.is_empty() {
                        local_adapter_options.insert(
                            cc_cli_adapters::MANAGED_PROVIDER_CUSTOM_ENV_OPTION.to_string(),
                            serde_json::to_value(&provider_custom_vars)?,
                        );
                    }
                }

                // docs/113：启动档选了 hub 投递且这次组合支持时，把共享 MCP 收成一条 ccpanes-hub
                let hub_injection = launch_uses_mcp_hub(
                    resolved_profile.as_ref(),
                    &injection_profile,
                    runtime_kind,
                )
                .then(|| {
                    let info = orchestrator_info_for_launch.as_ref()?;
                    crate::services::mcp_hub::apply_hub_injection(
                        &effective_shared_mcp_urls,
                        &shared_mcp_config,
                        info.port,
                        &info.token,
                    )
                })
                .flatten();
                let (shared_mcp_urls, hub_covered_mcp_servers) = match hub_injection {
                    Some(hub) => {
                        info!(
                            session_id = %session_id,
                            covered = ?hub.covered,
                            "create_session: shared MCP served through ccpanes-hub"
                        );
                        (hub.urls, hub.covered)
                    }
                    None => (effective_shared_mcp_urls, Vec::new()),
                };
                let mut shared_mcp_stdio = shared_mcp_stdio;
                let mut shared_mcp_remote = shared_mcp_remote;
                shared_mcp_stdio.retain(|name, _| shared_mcp_urls.contains_key(name));
                shared_mcp_remote.retain(|name, _| shared_mcp_urls.contains_key(name));

                let ctx = CliAdapterContext {
                    session_id: session_id.clone(),
                    project_path: project_path.to_string(),
                    workspace_path: workspace_path.map(|s| s.to_string()),
                    provider: provider.clone(),
                    executable_override: self
                        .settings_service
                        .get_settings()
                        .cli_launchers
                        .command_for(cli_tool_id)
                        .map(str::to_string),
                    adapter_options: local_adapter_options,
                    resume_id: resume_id.map(|s| s.to_string()),
                    issued_session_id: issued_session_id.clone(),
                    skip_mcp: effective_skip_mcp,
                    skip_ccpanes_mcp: effective_skip_ccpanes_mcp,
                    yolo_mode: effective_yolo_mode,
                    append_system_prompt: effective_prompt,
                    initial_prompt: initial_prompt.map(|s| s.to_string()),
                    orchestrator_port: orchestrator_info_for_launch.as_ref().map(|i| i.port),
                    orchestrator_token: orchestrator_info_for_launch
                        .as_ref()
                        .map(|i| i.token.clone()),
                    launch_id: launch_id.map(|s| s.to_string()),
                    data_dir: self.app_paths.data_dir().to_path_buf(),
                    shared_mcp_urls,
                    shared_mcp_stdio,
                    shared_mcp_remote,
                    hub_covered_mcp_servers,
                    allowed_mcp_server_ids,
                    disable_unlisted_mcp_servers,
                    skill_mount_paths: {
                        let mut paths = skill_mount_paths_for_profile(
                            resolved_profile.as_ref(),
                            &self.app_paths.builtin_skills_dir(),
                            workspace_skill_mount_root.as_deref(),
                        );
                        if let Some(mount) = &library_skill_mount {
                            paths.push(mount.dir.to_string_lossy().into_owned());
                        }
                        paths
                    },
                    workspace_mcp_servers: workspace_mcp_servers.clone(),
                };

                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.config.begin",
                    "started",
                );
                let mut result = adapter.build_command(&ctx)?;
                for notice in cc_cli_adapters::launch_notices::take(&session_id) {
                    warn!(
                        session_id = %session_id,
                        cli_tool = cli_tool.as_id(),
                        kind = notice.kind,
                        reason = notice.reason,
                        "{}",
                        notice.message
                    );
                    if let Some(emitter) = self.emitter.read().as_ref() {
                        let _ = emitter.emit(
                            EV::TERMINAL_LAUNCH_WARNING,
                            serde_json::json!({
                                "kind": notice.kind,
                                "reason": notice.reason,
                                "message": notice.message,
                                "sessionId": session_id,
                                "launchId": launch_id,
                                "projectPath": project_path,
                                "cliTool": cli_tool.as_id(),
                                "runtimeKind": runtime_kind,
                            }),
                        );
                    }
                }
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.config.end",
                    "ok",
                );
                if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
                    && provider_plan.mode == ProviderMode::Managed
                {
                    if let Some(agent_root) = result
                        .env_inject
                        .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
                    {
                        self.inject_managed_pi_skills(Path::new(agent_root));
                    } else {
                        warn!(session_id = %session_id, "managed Pi-family launch did not provide an isolated agent root");
                    }
                }
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.executable.resolved",
                    "ok",
                );
                if provider_plan.mode == ProviderMode::Managed {
                    result
                        .env_remove
                        .extend(provider_conflict_env_remove.iter().cloned());
                    result.env_remove.sort();
                    result.env_remove.dedup();
                }
                env_vars.extend(result.env_inject);
                // 用户填的环境变量（供应商 + 账号两层）优先于适配器自动注入的同名变量。
                env_vars.extend(provider_custom_vars.clone());
                (result.command, result.args, result.env_remove)
            };
            (cwd, cmd, cmd_args, cmd_env_remove, None)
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
        let rollout_cwds = if let Some(wsl) = wsl {
            let mut paths: Vec<String> = wsl_rollout_cwd.clone().into_iter().collect();
            if let Some(workspace_remote_path) = wsl
                .workspace_remote_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
            {
                paths.push(workspace_remote_path.to_string());
            }
            if !wsl.remote_path.trim().is_empty()
                && !paths.iter().any(|path| path == &wsl.remote_path)
            {
                paths.push(wsl.remote_path.clone());
            }
            paths
        } else if ssh.is_none() {
            vec![local_cwd.to_string()]
        } else {
            Vec::new()
        };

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

        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.command.final",
            "ok",
        );
        self.ensure_launch_active(launch_id, "launch.pty.begin")?;
        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.pty.begin",
            "started",
        );
        // SSH 会话不参与生产者暂停：同主机多终端共享一个 ssh2 Session，停读一个
        // channel 会阻塞共享传输拖垮其他终端；且 keepalive 只在 read() 的 WouldBlock
        // 分支里发（15s），park 超时即掉线。改由有界通道整段丢弃 + desync 兜底。
        let is_ssh_session = ssh.is_some() && ssh_remote_command.is_some();
        let spawn_attempt = match (ssh, ssh_remote_command.as_ref()) {
            (Some(connection), Some((remote_command, secret_env))) => spawn_ssh_terminal(
                &self.ssh_connection_service,
                SshTerminalConfig {
                    connection,
                    remote_command,
                    secret_env,
                    cols,
                    rows,
                },
            ),
            _ => spawn_pty(config),
        };
        let spawn_result = match spawn_attempt {
            Ok(result) => {
                info!(
                    session_id = %session_id,
                    command = %command_for_log,
                    launch_claude,
                    "create_session: terminal spawned successfully"
                );
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.pty.spawned",
                    "ok",
                );
                result
            }
            Err(e) => {
                log_launch_stage(
                    launch_id,
                    Some(&session_id),
                    cli_tool,
                    runtime_kind,
                    launch_trace_started_at,
                    "launch.failed",
                    "pty.spawn",
                );
                error!(
                    session_id = %session_id,
                    command = %command_for_log,
                    cwd = %cwd_for_log,
                    err = %e,
                    "create_session: PTY spawn FAILED"
                );
                wsl_codex::cleanup_session_mcp_configs(self.app_paths.data_dir(), &session_id);
                return Err(e);
            }
        };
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
        // Claude 发号成功：广播确定性 resume id（后端监听写 launch_history 并转发前端）
        if let Some(ref issued) = issued_session_id {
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
                    "wslDistro": effective_wsl_distro.clone(),
                }),
            );
        }

        // 策略下发结果进状态（docs/45：只 warn 等于静默降级）。SSH 为 None，不写条目。
        // WSL：Job 管的只是 wsl.exe 壳，真正的配额是 Linux 侧 scope——以它的结果为准。
        if let Some(outcome) = wsl_scope_outcome
            .as_ref()
            .or(spawn_result.policy_outcome.as_ref())
        {
            let mut status = ResourcePolicyStatus::from_outcome(outcome, &resource_policy);
            if matches!(wsl_scope_outcome, Some(PolicyOutcome::Applied)) {
                // scope 真的建起来了：cgroup 读数可用，Applied 也要把限了什么说出来。
                status.wsl_scope = true;
                status.reason = wsl_scope_summary.clone();
            }
            self.resource_policy_store
                .write()
                .insert(session_id.clone(), status);
        }

        let process = spawn_result.process;
        let mut launch_guard =
            launch_threads::LaunchThreadGuard::new(self, &session_id, process.clone());
        // Unstarted reader/writer handles must drop before the guard closes ConPTY.
        let mut reader = spawn_result.reader;
        let writer = spawn_result.writer;
        let writer_tx = spawn_terminal_writer(session_id.clone(), writer)
            .map_err(|error| launch_threads::spawn_error("writer", error))?;
        let read_writer_tx = writer_tx.clone();

        // 状态追踪
        let status = Arc::new(Mutex::new(SessionStatus::Active));
        let _ = job_memory_emit_ctx.set(JobMemoryEmitContext {
            status: Arc::clone(&status),
            pid: process.pid(),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: effective_wsl_distro.clone(),
        });
        let hook_updated_at = Arc::new(Mutex::new(None));
        let exit_code = Arc::new(Mutex::new(None));
        let last_output_at = Arc::new(Mutex::new(Instant::now()));
        let cancelled = Arc::new(AtomicBool::new(false));
        let output_buffer = Arc::new(Mutex::new(OutputBuffer::with_size(
            LIVE_OUTPUT_MAX_LINES,
            LIVE_OUTPUT_MAX_BYTES,
            cols,
            rows,
        )));
        // replay 上限跟随用户的 scrollback 设置：把 scrollback 调到 50k 行的用户
        // 不该在 attach/desync 重建时被 8MB 的硬编码窗口白白截史。
        let replay_buffer = Arc::new(Mutex::new(ReplayBuffer::new(live_replay_max_bytes(
            self.settings_service.get_settings().terminal.scrollback,
        ))));
        if let Ok(mut replay) = replay_buffer.lock() {
            replay.record_geometry(cols, rows);
        }
        let paste_ready = Arc::new(AtomicBool::new(false));
        let output_flow = Arc::new(if is_ssh_session {
            OutputFlowGate::disabled()
        } else {
            OutputFlowGate::new()
        });
        output_flow.attach_session_id(&session_id);
        let reader_watch = Arc::new(ReaderIoWatch::new());

        // sanitize 可开关兜底（默认关闭 — dwFlags=0 应该解决了根本问题）
        #[cfg(windows)]
        let disable_sanitize = self
            .settings_service
            .get_settings()
            .terminal
            .disable_conpty_sanitize
            .unwrap_or(true);

        // 保存 PID 用于 reader 线程状态推送
        let session_pid = process.pid();
        // 为等待线程 clone 一份 process 引用
        let process_for_wait = Arc::clone(&process);
        let wait_pi_managed_state_cleanup = managed_pi_state_cleanup.clone();
        let wait_wsl_pi_state_cleanup = managed_wsl_pi_state_cleanup.clone();

        // 保存会话
        let mut register = || -> Result<()> {
            // Cancellation and registration use one lock order so a timeout racing this block
            // either consumes the marker here or observes and kills the inserted session.
            let mut cancelled_launches = self
                .cancelled_launches
                .lock()
                .map_err(|_| anyhow!("cancelled launches lock poisoned"))?;
            if launch_id.is_some_and(|id| cancelled_launches.remove(id).is_some()) {
                drop(cancelled_launches);
                let _ = process.kill();
                return Err(anyhow::Error::new(launch_cancelled_error(
                    launch_id,
                    "launch.session.register",
                )));
            }
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow!("sessions lock poisoned"))?;
            sessions.insert(
                session_id.clone(),
                TerminalSession {
                    launch_id: launch_id.map(str::to_string),
                    project_path: project_path.to_string(),
                    runtime_kind: runtime_kind.to_string(),
                    wsl_distro: effective_wsl_distro.clone(),
                    cli_tool,
                    process: Arc::clone(&process),
                    writer_tx: writer_tx.clone(),
                    status: status.clone(),
                    hook_updated_at: hook_updated_at.clone(),
                    exit_code: exit_code.clone(),
                    last_output_at: last_output_at.clone(),
                    cancelled: cancelled.clone(),
                    output_buffer: output_buffer.clone(),
                    replay_buffer: replay_buffer.clone(),
                    paste_ready: paste_ready.clone(),
                    output_flow: output_flow.clone(),
                    reader_watch: reader_watch.clone(),
                    managed_pi_state_cleanup: managed_pi_state_cleanup.clone(),
                    managed_wsl_pi_state_cleanup: managed_wsl_pi_state_cleanup.clone(),
                },
            );
            pending_pi_managed_state_cleanup.disarm();
            pending_wsl_pi_state_cleanup.disarm();
            Ok(())
        };
        let registered = match publisher {
            Some(publish) => publish(&session_id, &mut register),
            None => register(),
        };
        if let Err(error) = registered {
            if let Ok(mut sessions) = self.sessions.lock() {
                sessions.remove(&session_id);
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
        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.session.registered",
            "ok",
        );
        // 会话已登记：之后由会话退出 / 关闭撤网关路由。
        redact_route.disarm();

        // 启动输出批量合并线程（减少 IPC 事件频率，防止 WKWebView 主线程死锁）
        // 策略：≥16KB 或固定截止时间刷出；普通输出 16ms，键盘交互期间 2ms。
        // 每个 chunk 附带 ReplayBuffer 记账的 end seq（同一字节流同一计数，M3b-2）；
        // 合批时取批内最后一个 chunk 的 end seq，emit 是整数个 read-chunk 拼接，
        // 前端见到的任何 endSeq 必落 chunk 边界。
        // 有界兜底（B-1）：生产者暂停是主机制，正常情况下根本触不到这个上限；
        // 它只在 pause 被关掉、对端无回执能力、或洪流快过闸门反应时兜底。容量与
        // WS 层对齐（ws_emitter.rs SESSION_CHANNEL_CAPACITY = 256）。
        //
        // **发送端必须 try_send 而非阻塞 send**：reader 线程一旦阻塞在 send() 里就
        // 看不到 cancelled（terminal_service.rs 循环顶部才检查），kill 会话会挂起。
        let (batch_tx, batch_rx) =
            std::sync::mpsc::sync_channel::<(String, Option<u64>)>(OUTPUT_BATCH_CHANNEL_CAPACITY);
        let batch_emitter = emitter.clone();
        let batch_sid = session_id.clone();
        let batch_flow = output_flow.clone();
        let batch_thread = crate::pty::thread::spawn_named("cc-panes-pty-batch", move || {
            const BATCH_SIZE_THRESHOLD: usize = 16384; // 16KB

            // 只有**真正发出去**的批才计 in-flight（B-5）。emit 返回 Err 时字节根本
            // 没到前端（例如 Windows webview 恢复期 emits 被挂起），照样记账就是
            // 凭空造出一笔永远等不到 ACK 的债，Stage 3 的闸门会据此把生产者永久暂停。
            let note_emitted = |flow: &OutputFlowGate, emitted: bool, end_seq: Option<u64>| {
                if emitted {
                    flow.note_sent(end_seq);
                }
            };

            let mut batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
            let mut batch_end_seq: Option<u64> = None;
            let mut batch_clock = output_batch_clock::OutputBatchClock::default();
            loop {
                match batch_rx.recv_timeout(batch_clock.wait(Instant::now())) {
                    Ok((data, end_seq)) => {
                        batch_clock.note_data(Instant::now());
                        batch.push_str(&data);
                        batch_end_seq = end_seq;
                        // 排空通道中已有的数据
                        while let Ok((more, more_seq)) = batch_rx.try_recv() {
                            batch.push_str(&more);
                            batch_end_seq = more_seq;
                            if batch.len() >= BATCH_SIZE_THRESHOLD {
                                break;
                            }
                        }
                        // 达到大小阈值则立即刷出；击键回显也走这条快路，不必等满
                        // 16ms 窗口——回显延迟是用户直接可感知的（Orca
                        // src/main/ipc/pty.ts:2681-2682 同款判据）。
                        if batch.len() >= BATCH_SIZE_THRESHOLD
                            || batch_flow.is_interactive_echo(batch.len())
                            || batch_clock.due(Instant::now())
                        {
                            let end_seq = batch_end_seq.take();
                            let emitted =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    batch_emitter
                                        .emit(
                                            EV::TERMINAL_OUTPUT,
                                            serde_json::to_value(&TerminalOutput {
                                                session_id: batch_sid.clone(),
                                                data: std::mem::take(&mut batch),
                                                end_seq,
                                                geometry: batch_flow.take_geometry(),
                                            })
                                            .unwrap_or_default(),
                                        )
                                        .is_ok()
                                }))
                                .unwrap_or(false);
                            note_emitted(&batch_flow, emitted, end_seq);
                            batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
                            batch_clock.clear();
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        // 超时：刷出累积的数据（保证低吞吐场景下数据不滞留）
                        if !batch.is_empty() {
                            let end_seq = batch_end_seq.take();
                            let emitted =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    batch_emitter
                                        .emit(
                                            EV::TERMINAL_OUTPUT,
                                            serde_json::to_value(&TerminalOutput {
                                                session_id: batch_sid.clone(),
                                                data: std::mem::take(&mut batch),
                                                end_seq,
                                                geometry: batch_flow.take_geometry(),
                                            })
                                            .unwrap_or_default(),
                                        )
                                        .is_ok()
                                }))
                                .unwrap_or(false);
                            note_emitted(&batch_flow, emitted, end_seq);
                            batch = String::with_capacity(BATCH_SIZE_THRESHOLD);
                        }
                        batch_clock.clear();
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        // 读取线程退出，刷出残留数据
                        if !batch.is_empty() {
                            let end_seq = batch_end_seq.take();
                            let emitted =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    batch_emitter
                                        .emit(
                                            EV::TERMINAL_OUTPUT,
                                            serde_json::to_value(&TerminalOutput {
                                                session_id: batch_sid.clone(),
                                                data: batch,
                                                end_seq,
                                                geometry: batch_flow.take_geometry(),
                                            })
                                            .unwrap_or_default(),
                                        )
                                        .is_ok()
                                }))
                                .unwrap_or(false);
                            note_emitted(&batch_flow, emitted, end_seq);
                        }
                        break;
                    }
                }
            }
        })
        .map_err(|error| launch_threads::spawn_error("output batcher", error))?;

        // 会话 id 捕获（终端标题 / 会话目录扫描）：方式由适配器声明。
        let mut osc_capture = resume_capture::start(
            self.resume_id_strategy(cli_tool),
            resume_capture::ResumeCaptureContext {
                session_id: session_id.clone(),
                runtime_kind: runtime_kind.to_string(),
                launch_id: launch_id.map(str::to_string),
                project_path: project_path.to_string(),
                workspace_path: workspace_path.map(str::to_string),
                wsl_distro: effective_wsl_distro.clone(),
                launch_started_at,
                resuming: resume_id.is_some(),
                capture_cwd: wsl_rollout_cwd
                    .clone()
                    .unwrap_or_else(|| local_cwd.to_string()),
                rollout_cwds,
                login_account_dir: login_account_dir.clone(),
            },
            &emitter,
        );

        // 启动读取线程（含状态检测 + UTF-8 安全）
        let sid = session_id.clone();
        let read_emitter = emitter.clone();
        let read_status = status.clone();
        let read_hook_updated_at = hook_updated_at.clone();
        let read_last_output = last_output_at.clone();
        let read_cancelled = cancelled.clone();
        let read_notifier = notifier.clone();
        let _settings_svc = settings_service.clone();
        let read_output_buffer = output_buffer.clone();
        let read_replay_buffer = replay_buffer.clone();
        let read_paste_ready = paste_ready.clone();
        let read_output_flow = output_flow.clone();
        let read_watch = reader_watch.clone();
        // 每会话只警告一次：队列满往往是连续的，逐 chunk 打日志会把日志刷爆。
        let read_desync_warned = Arc::new(AtomicBool::new(false));
        let reader_pid = session_pid;
        let read_ssh_auth_runtime = ssh_auth_runtime.clone();
        // 阶段 2.8：把状态机引用 clone 进 read 线程，用于"ANSI 推断降级"判定
        let read_machines = self.state_machine.clone();
        // F5：OSC 9;4 徽章旁路存储 clone 进 read 线程（Progress 信号落盘点）
        let read_osc_store = Arc::clone(&self.osc_progress_store);
        let read_policy_store = Arc::clone(&self.resource_policy_store);
        let read_memory_store = Arc::clone(&self.job_memory_warning_store);
        let read_runtime_kind = runtime_kind.to_string();
        let read_wsl_distro = effective_wsl_distro.clone();
        let osc_status = read_status.clone();
        let osc_hook_at = read_hook_updated_at.clone();
        let osc_notifier = read_notifier.clone();
        // OSC 7501 按 PTY 的 CLI 限定来源（任何程序都能吐出这个格式）。
        let read_osc7501_scope =
            osc_state_detect::Osc7501Scope::for_cli_tool(&self.cli_registry, cli_tool.as_id());
        // 自报终端状态的 CLI 才把一轮的开始 / 结束转给桌面；有 hook 的走 HTTP，不重复报。
        let osc_reports_turns = self
            .cli_registry
            .get(cli_tool.as_id())
            .is_some_and(|adapter| adapter.terminal_state().is_some());
        let osc_fallback = std::sync::LazyLock::new(move || {
            osc_fallback_state_machine(osc_status, osc_hook_at, osc_notifier, osc_reports_turns)
        });
        let reader_thread = crate::pty::thread::spawn_named("cc-panes-pty-reader", move || {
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
            let mut osc_detector = osc_state_detect::OscStateDetector::new().with_osc7501_scope(
                read_osc7501_scope,
            );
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
                    let _ = read_emitter
                        .emit(EV::TERMINAL_DESYNC, serde_json::json!({ "sessionId": sid }));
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
                        let output_bytes = &sanitize_windows_output(
                            &buf[..n],
                            &mut sanitize_state,
                            disable_sanitize,
                        );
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
                        let read_state_machine = read_machines.lock().ok().and_then(|slot| slot.clone());
                        osc_detector.process(data.as_bytes(), |signal| {
                            apply_osc_progress_signal(&read_osc_store, &sid, &signal);
                            apply_osc_signal(read_state_machine.as_ref().unwrap_or_else(|| &osc_fallback), &sid, signal);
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
                        let raw_strong_waiting = raw_inferred == SessionStatus::WaitingInput && strong_waiting;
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
                                let _ = read_emitter.emit(
                                    EV::TERMINAL_DESYNC,
                                    serde_json::json!({ "sessionId": sid }),
                                );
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
                                        let password =
                                            ssh_password_response(&runtime.saved_password);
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
        }).map_err(|error| launch_threads::spawn_error("reader", error))?;

        // 启动等待线程
        let sid = session_id.clone();
        let wait_emitter = emitter;
        let exit_status = status;
        let wait_notifier = notifier;
        let sessions_for_wait = Arc::clone(&self.sessions);
        let dead_buffers_for_wait = Arc::clone(&self.dead_buffers);
        let cold_replay_suppressed_for_wait = Arc::clone(&self.cold_replay_suppressed);
        let input_mutexes_for_wait = Arc::clone(&self.input_mutexes);
        let wait_paste_ready = paste_ready;
        let wait_output_flow = output_flow;
        let wait_pid = session_pid;
        let wait_resume_diag = resume_diag;
        let wait_output_buffer = output_buffer.clone();
        let wait_exit_code = exit_code.clone();
        let wait_spawned_at = Instant::now();
        let wait_data_dir = self.app_paths.data_dir().to_path_buf();
        let wait_machines = self.state_machine.clone();
        // F5：徽章旁路存储 clone 进 wait 线程（退出时清条目 + 最终状态注入）
        let wait_osc_store = Arc::clone(&self.osc_progress_store);
        let wait_policy_store = Arc::clone(&self.resource_policy_store);
        let wait_memory_store = Arc::clone(&self.job_memory_warning_store);
        let wait_runtime_kind = runtime_kind.to_string();
        let wait_wsl_distro = effective_wsl_distro.clone();
        let wait_app_paths = self.app_paths.clone();
        // 原生 CLI 缺失判定（WSL）所需的上下文：发号的 resume id 要随告警一起带回
        // app 侧写墓碑，否则 launch_history 里留着一个从未存在过的会话 id，重启恢复
        // 会拿它去 `claude --resume`。
        let wait_is_wsl = wsl.is_some();
        let wait_cli_tool_id = cli_tool.as_id().to_string();
        let wait_launch_id = launch_id.map(str::to_string);
        let wait_issued_resume_id = issued_session_id.clone();
        crate::pty::thread::spawn_named("cc-panes-pty-wait", move || {
            let waited_exit_code = match process_for_wait.wait() {
                Ok(status) => Some(status.code().unwrap_or(-1)),
                Err(error) => { warn!(%error, session_id = %sid, "PTY wait failed; no exit proof available"); None }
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
            wait_policy_store.write().remove(&sid);
            wait_memory_store.write().remove(&sid);

            let archive_lines = wait_output_buffer.lock().map(|buffer| buffer.get_recent(0));
            if let Ok(lines) = archive_lines {
                if let Err(error) = output_archive::persist(&wait_app_paths, &sid, &lines, waited_exit_code) {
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
        }).map_err(|error| launch_threads::spawn_error("process waiter", error))?;
        launch_guard.disarm();

        log_launch_stage(
            launch_id,
            Some(&session_id),
            cli_tool,
            runtime_kind,
            launch_trace_started_at,
            "launch.ready",
            "ok",
        );
        info!(session_id = %session_id, project = %project_path, launch_claude, "Terminal session created");
        Ok(create_session_outcome(session_id, false, &provider_plan))
    }
}
