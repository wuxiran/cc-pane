//! 启动前的解析：供应商与凭据、MCP、技能提示词。

use super::*;
use std::collections::BTreeMap;

/// 一次启动的基本信息，各步骤共用，只读。
#[derive(Clone, Copy)]
pub(super) struct LaunchScope<'a> {
    pub(super) launch_id: Option<&'a str>,
    pub(super) project_path: &'a str,
    pub(super) workspace_name: Option<&'a str>,
    pub(super) workspace_path: Option<&'a str>,
    /// 请求里显式指定的启动目录。
    pub(super) launch_cwd: Option<&'a str>,
    /// 本机启动目录：显式目录 → 工作空间 → 项目。
    pub(super) local_cwd: &'a str,
    pub(super) cli_tool: CliTool,
    pub(super) resume_id: Option<&'a str>,
    pub(super) runtime: LaunchRuntime,
    pub(super) runtime_kind: &'a str,
    pub(super) launch_trace_started_at: Instant,
    pub(super) ssh: Option<&'a SshConnectionInfo>,
    pub(super) wsl: Option<&'a WslLaunchInfo>,
    pub(super) resolved_profile: &'a Option<LaunchProfile>,
    pub(super) resolved_workspace: &'a Option<crate::models::Workspace>,
    pub(super) workspace_skill_name: Option<&'a str>,
}

impl LaunchScope<'_> {
    pub(super) fn stage(&self, session_id: Option<&str>, stage: &str, outcome: &str) {
        log_launch_stage(
            self.launch_id,
            session_id,
            self.cli_tool,
            self.runtime_kind,
            self.launch_trace_started_at,
            stage,
            outcome,
        );
    }
}

/// 请求里与供应商有关的选择。
pub(super) struct ProviderRequest<'a> {
    pub(super) selection: LaunchProviderSelection,
    pub(super) provider_id: Option<&'a str>,
    pub(super) account_id: Option<&'a str>,
    pub(super) model_id: Option<&'a str>,
    pub(super) adapter_options: Option<&'a HashMap<String, serde_json::Value>>,
}

/// 供应商解析成环境变量后的结果。密钥只进本次启动。
pub(super) struct LaunchCredentials {
    pub(super) env_vars: HashMap<String, String>,
    pub(super) provider_vars: HashMap<String, String>,
    pub(super) provider_custom_vars: HashMap<String, String>,
    pub(super) provider: Option<CliProvider>,
    pub(super) provider_conflict_env_remove: Vec<String>,
    pub(super) login_account_dir: Option<PathBuf>,
    /// 会话登记前一直由启动流程持有，中途失败时随之撤掉网关路由。
    pub(super) redact_route: redact_gateway_launch::RedactRouteGuard,
}

pub(super) struct LaunchMcp {
    pub(super) effective_skip_mcp: bool,
    pub(super) effective_skip_ccpanes_mcp: bool,
    pub(super) wsl_skip_mcp: bool,
    pub(super) injection_profile: cc_cli_adapters::InjectionProfile,
    pub(super) sidecar_resource_dir: Option<PathBuf>,
    pub(super) shared_mcp_config: SharedMcpConfig,
    pub(super) effective_shared_mcp_urls: HashMap<String, String>,
    pub(super) shared_mcp_stdio: BTreeMap<String, serde_json::Value>,
    pub(super) shared_mcp_remote: BTreeMap<String, cc_cli_adapters::RemoteMcpSpec>,
    pub(super) workspace_mcp_servers: BTreeMap<String, serde_json::Value>,
    pub(super) allowed_mcp_server_ids: Vec<String>,
    pub(super) disable_unlisted_mcp_servers: bool,
    pub(super) selected_mcp_config_toml: String,
    /// 调用方附加的 HTTP MCP（已校验、已按 CLI 能力过滤），本机 / WSL 分支各自并进去。
    pub(super) extra_mcp: ExtraMcpInjection,
}

pub(super) struct LaunchSkills {
    pub(super) library_skill_mount: Option<crate::services::library_skill_sets::LibrarySkillMount>,
    pub(super) profile_skill_prompt: Option<String>,
    pub(super) launch_append_system_prompt: Option<String>,
}

impl TerminalService {
    /// 合并启动选项并选定供应商，返回（adapter options, 供应商方案）。
    pub(super) fn resolve_launch_provider(
        &self,
        scope: &LaunchScope<'_>,
        request: ProviderRequest<'_>,
        performance_settings: &crate::models::performance_settings::PerformanceSettings,
    ) -> Result<(HashMap<String, serde_json::Value>, ResolvedProviderPlan)> {
        let LaunchScope {
            cli_tool,
            runtime,
            runtime_kind,
            resolved_profile,
            resolved_workspace,
            ..
        } = *scope;
        let ProviderRequest {
            selection: provider_selection,
            provider_id,
            account_id: provider_account_id,
            model_id,
            adapter_options: request_adapter_options,
        } = request;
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
        Ok((adapter_options, provider_plan))
    }

    /// 读出密钥与代理设置，生成子进程的基础环境变量。
    pub(super) fn resolve_launch_credentials(
        &self,
        scope: &LaunchScope<'_>,
        provider_plan: &ResolvedProviderPlan,
        extra_env: Option<&HashMap<String, String>>,
    ) -> Result<LaunchCredentials> {
        let LaunchScope {
            cli_tool, runtime, ..
        } = *scope;
        let mut env_vars = self.settings_service.get_proxy_env_vars();
        // 统一入口：供应商 + 账号 + 目标 CLI → 环境变量。密钥在这里读出，只进本次启动。
        let mut provider_launch_env = self.resolve_provider_launch_env(provider_plan, cli_tool)?;
        // docs/117：脱敏网关。开关开着且这次该走网关时改写上游地址；网关不可用直接报错拒绝启动。
        // 出站代理按子进程最终环境解析（设置 → runner extra_env → 供应商 / 账号），先合并再取。
        let gateway_proxy_env =
            redact_gateway_launch::gateway_proxy_env(&env_vars, extra_env, &provider_launch_env);
        let redact_route = self.route_through_redact_gateway(
            provider_plan,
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
        Ok(LaunchCredentials {
            env_vars,
            provider_vars,
            provider_custom_vars,
            provider,
            provider_conflict_env_remove,
            login_account_dir,
            redact_route,
        })
    }

    /// 解析这次启动要注入哪些 MCP 服务器。
    pub(super) fn resolve_launch_mcp(
        &self,
        scope: &LaunchScope<'_>,
        launch_profile_id: Option<&str>,
        skip_mcp: bool,
        extra_mcp_servers: &[crate::models::ExtraMcpServer],
        adapter_options: &mut HashMap<String, serde_json::Value>,
    ) -> Result<LaunchMcp> {
        let LaunchScope {
            project_path,
            workspace_name,
            cli_tool,
            runtime_kind,
            ssh,
            wsl,
            resolved_profile,
            resolved_workspace,
            ..
        } = *scope;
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
        if ssh.is_none() && !effective_skip_ccpanes_mcp && injection_profile.mcp.ctl_proxy {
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
                adapter_options,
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
        // 远程工作空间的工具由 cc-panes-ctl 提供；缺了它适配器会拒绝启动，不会退回本机工具。
        let adapter = self.cli_registry.get(cli_tool.as_id());
        if let (None, Some(adapter)) = (ssh, adapter) {
            let remote = crate::services::remote_workspace::check_launch(
                Path::new(project_path),
                &adapter.info().display_name,
                adapter.supports_remote_workspace(),
                runtime_kind,
            )?;
            let ctl = remote
                .then(|| {
                    super::super::ctl_sidecar::ctl_binary_path(sidecar_resource_dir.as_deref())
                })
                .flatten();
            if let Some(ctl) = ctl {
                adapter_options.insert(
                    cc_cli_adapters::remote_workspace::CTL_OPTION.to_string(),
                    serde_json::json!(ctl.to_string_lossy()),
                );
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
        scope.stage(None, "launch.mcp.resolved", "ok");
        // Workspace + project-overlay MCP servers (docs/98). Local sessions get everything;
        // stdio commands in mcp.json are written for this machine, so WSL only gets them when
        // the CLI can run them back on the host (Claude); the others get HTTP only. SSH gets none.
        let workspace_mcp_servers = if ssh.is_none() && !effective_skip_mcp {
            let mcp_layers = crate::services::McpConfigService::with_paths(self.app_paths.clone());
            let mut effective = mcp_layers.effective_servers(
                resolved_workspace
                    .as_ref()
                    .map(|w| w.name.as_str())
                    .or(workspace_name),
                project_path,
            );
            if wsl.is_some() && !injection_profile.runtimes.wsl.native_mcp_entries {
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
        let extra_mcp = ExtraMcpInjection::resolve(
            extra_mcp_servers,
            ExtraMcpScope {
                skip_mcp: effective_skip_mcp,
                cli_tool: cli_tool.as_id(),
                runtime_kind,
                injection_profile: &injection_profile,
                existing_names: already_injected_mcp_names(
                    &effective_shared_mcp_urls,
                    &workspace_mcp_servers,
                ),
            },
        );
        Ok(LaunchMcp {
            effective_skip_mcp,
            effective_skip_ccpanes_mcp,
            wsl_skip_mcp,
            injection_profile,
            sidecar_resource_dir,
            shared_mcp_config,
            effective_shared_mcp_urls,
            shared_mcp_stdio,
            shared_mcp_remote,
            workspace_mcp_servers,
            allowed_mcp_server_ids,
            disable_unlisted_mcp_servers,
            selected_mcp_config_toml,
            extra_mcp,
        })
    }

    /// 显式选中的启动配置因 CLI/运行环境不匹配被丢弃时，不无声回落：
    /// 记录 warn 并向前端广播提示，避免 YOLO 等 profile 级设置无声失效。
    pub(super) fn warn_profile_mismatch(
        &self,
        scope: &LaunchScope<'_>,
        diagnostic: &crate::services::launch_profile_service::ProfileResolutionDiagnostic,
        effective_yolo_mode: bool,
    ) {
        let LaunchScope {
            launch_id,
            project_path,
            cli_tool,
            runtime_kind,
            ..
        } = *scope;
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

    /// 合并会话提示词：请求自带、内置技能、工作空间技能、启动配置技能。
    pub(super) fn resolve_launch_skills(
        &self,
        scope: &LaunchScope<'_>,
        workspace_skill_service: &crate::services::WorkspaceSkillService,
        append_system_prompt: Option<&str>,
        effective_skip_ccpanes_mcp: bool,
    ) -> LaunchSkills {
        let LaunchScope {
            cli_tool,
            runtime_kind,
            resolved_profile,
            workspace_skill_name,
            ..
        } = *scope;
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
        LaunchSkills {
            library_skill_mount,
            profile_skill_prompt,
            launch_append_system_prompt,
        }
    }
}
