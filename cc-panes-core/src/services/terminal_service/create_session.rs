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
        let inputs = LaunchInputs {
            launch_id,
            project_path,
            workspace_path,
            launch_cwd,
            local_cwd,
            cli_tool,
            resume_id,
            initial_prompt,
            runtime_kind,
            launch_trace_started_at,
            session_id: &session_id,
            issued_session_id: &issued_session_id,
            shell_id: &shell_id,
            resolved_profile: &resolved_profile,
            resolved_workspace: &resolved_workspace,
            workspace_skill_name,
            workspace_skill_mount_root: &workspace_skill_mount_root,
            library_skill_mount: &library_skill_mount,
            provider: &provider,
            provider_plan: &provider_plan,
            provider_vars: &provider_vars,
            provider_custom_vars: &provider_custom_vars,
            provider_conflict_env_remove: &provider_conflict_env_remove,
            launch_append_system_prompt: &launch_append_system_prompt,
            effective_yolo_mode,
            sync_project_hooks,
            effective_skip_mcp,
            effective_skip_ccpanes_mcp,
            wsl_skip_mcp,
            injection_profile: &injection_profile,
            orchestrator_info_for_launch: &orchestrator_info_for_launch,
            shared_mcp_config: &shared_mcp_config,
            effective_shared_mcp_urls: &effective_shared_mcp_urls,
            shared_mcp_stdio: &shared_mcp_stdio,
            shared_mcp_remote: &shared_mcp_remote,
            workspace_mcp_servers: &workspace_mcp_servers,
            allowed_mcp_server_ids: &allowed_mcp_server_ids,
            disable_unlisted_mcp_servers,
            selected_mcp_config_toml: &selected_mcp_config_toml,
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
        let reader = spawn_result.reader;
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
        let batch_thread = output_batcher::OutputBatcher {
            session_id: session_id.clone(),
            emitter: emitter.clone(),
            output_flow: output_flow.clone(),
            receiver: batch_rx,
        }
        .spawn()?;

        // 会话 id 捕获（终端标题 / 会话目录扫描）：方式由适配器声明。
        let osc_capture = resume_capture::start(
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
        let reader_thread = output_reader::OutputReader {
            session_id: session_id.clone(),
            cli_tool,
            pid: session_pid,
            reader,
            batch_tx,
            writer_tx: read_writer_tx,
            emitter: emitter.clone(),
            notifier: notifier.clone(),
            status: status.clone(),
            hook_updated_at: hook_updated_at.clone(),
            last_output_at: last_output_at.clone(),
            cancelled: cancelled.clone(),
            output_buffer: output_buffer.clone(),
            replay_buffer: replay_buffer.clone(),
            paste_ready: paste_ready.clone(),
            output_flow: output_flow.clone(),
            watch: reader_watch.clone(),
            ssh_auth_runtime: ssh_auth_runtime.clone(),
            osc_capture,
            osc7501_scope: osc_state_detect::Osc7501Scope::for_cli_tool(
                &self.cli_registry,
                cli_tool.as_id(),
            ),
            osc_reports_turns: self
                .cli_registry
                .get(cli_tool.as_id())
                .is_some_and(|adapter| adapter.terminal_state().is_some()),
            state_machine: self.state_machine.clone(),
            osc_progress_store: Arc::clone(&self.osc_progress_store),
            resource_policy_store: Arc::clone(&self.resource_policy_store),
            job_memory_store: Arc::clone(&self.job_memory_warning_store),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: effective_wsl_distro.clone(),
            #[cfg(windows)]
            disable_sanitize,
        }
        .spawn()?;

        // 启动等待线程
        exit_waiter::ExitWaiter {
            session_id: session_id.clone(),
            process: process_for_wait,
            pid: session_pid,
            spawned_at: Instant::now(),
            reader_thread,
            batch_thread,
            emitter,
            notifier,
            status,
            exit_code: exit_code.clone(),
            output_buffer: output_buffer.clone(),
            paste_ready,
            output_flow,
            sessions: Arc::clone(&self.sessions),
            dead_buffers: Arc::clone(&self.dead_buffers),
            cold_replay_suppressed: Arc::clone(&self.cold_replay_suppressed),
            input_mutexes: Arc::clone(&self.input_mutexes),
            state_machine: self.state_machine.clone(),
            osc_progress_store: Arc::clone(&self.osc_progress_store),
            resource_policy_store: Arc::clone(&self.resource_policy_store),
            job_memory_store: Arc::clone(&self.job_memory_warning_store),
            runtime_kind: runtime_kind.to_string(),
            wsl_distro: effective_wsl_distro.clone(),
            data_dir: self.app_paths.data_dir().to_path_buf(),
            app_paths: self.app_paths.clone(),
            pi_state_cleanup: wait_pi_managed_state_cleanup,
            wsl_pi_state_cleanup: wait_wsl_pi_state_cleanup,
            resume_diag,
            is_wsl: wsl.is_some(),
            cli_tool_id: cli_tool.as_id().to_string(),
            launch_id: launch_id.map(str::to_string),
            issued_resume_id: issued_session_id.clone(),
        }
        .spawn()?;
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
