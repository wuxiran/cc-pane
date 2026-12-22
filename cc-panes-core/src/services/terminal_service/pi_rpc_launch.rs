//! Pi / OMP 的 RPC 启动与托管状态目录。

use super::*;

impl TerminalService {
    /// Publish only explicitly Pi-compatible bundled Skills into a managed
    /// launch's isolated Pi state. Native Pi continues to use its own global
    /// agent root and is handled by startup-wide skill publication instead.
    pub(super) fn inject_managed_pi_skills(&self, agent_root: &Path) {
        let templates_dir = self.effective_sidecar_resource_dir().map(|resource_dir| {
            resource_dir
                .join("resources")
                .join("claude-bundle")
                .join("default-skills")
        });
        let Some(templates_dir) = templates_dir else {
            warn!("managed Pi skill injection skipped because bundled resources are unavailable");
            return;
        };
        if !templates_dir.join("manifest.json").is_file() {
            warn!(
                path = %templates_dir.display(),
                "managed Pi skill injection skipped because the bundled manifest is missing"
            );
            return;
        }
        DefaultSkillService::new(templates_dir)
            .inject_pi_skills_to_agent_root(agent_root, env!("CARGO_PKG_VERSION"));
    }

    /// Resolve a local Pi RPC launch through the same profile/provider path as
    /// a terminal launch, without creating a PTY-backed terminal session.
    ///
    /// The caller starts the returned process through [`PiRpcService`]. An
    /// initial prompt is deliberately not included in the command line: the
    /// RPC owner must submit it after start via Pi's JSONL `prompt` command so
    /// the response id and subsequent events remain observable.
    pub fn build_pi_rpc_launch_spec(
        &self,
        request: &CreateSessionRequest,
    ) -> AppResult<PiRpcLaunchSpec> {
        let cli_tool = request.effective_cli_tool();
        if cli_tool != CliTool::Pi {
            return Err(AppError::coded(
                "PI_RPC_TOOL_REQUIRED",
                "Pi RPC launch requires cliTool 'pi'",
            ));
        }
        if request.ssh.is_some() || request.wsl.is_some() {
            return Err(AppError::coded(
                "PI_RPC_LOCAL_ONLY",
                "Pi RPC is currently available only for local launches",
            ));
        }

        validate_launch_cwd(
            &request.project_path,
            request
                .launch_cwd
                .as_deref()
                .or(request.workspace_path.as_deref()),
            LaunchRuntime::Local,
        )?;

        let resolved_workspace = request.workspace_name.as_deref().and_then(|name| {
            self.workspace_service
                .read()
                .as_ref()
                .and_then(|service| service.get_workspace(name).ok())
        });
        let (resolved_profile, _) = self
            .launch_profile_service
            .read()
            .as_ref()
            .map(|service| {
                service.resolve_launch_profile_with_diagnostic(
                    request.launch_profile_id.as_deref(),
                    resolved_workspace.as_ref(),
                    None,
                    Some(cli_tool.as_id()),
                    Some("local"),
                )
            })
            .unwrap_or((None, None));
        let profile_provider_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.provider_id.as_deref());
        let profile_model_id = resolved_profile
            .as_ref()
            .and_then(|profile| profile.model_id.as_deref());
        let mut adapter_options = resolved_profile
            .as_ref()
            .map(|profile| profile.adapter_options.clone())
            .unwrap_or_default();
        if let Some(request_options) = request.adapter_options.as_ref() {
            for (key, value) in request_options {
                adapter_options.insert(key.clone(), value.clone());
            }
        }

        let pi_options =
            PiAdapterOptions::from_adapter_options(&adapter_options).map_err(|error| {
                AppError::coded(
                    "PI_OPTIONS_INVALID",
                    format!("Invalid Pi launch options: {error}"),
                )
            })?;
        if pi_options.transport != PiTransport::Rpc {
            return Err(AppError::coded(
                "PI_RPC_TRANSPORT_REQUIRED",
                "Pi RPC launch requires adapter option piTransport='rpc'",
            ));
        }

        let workspace_provider_id = resolved_workspace
            .as_ref()
            .and_then(|workspace| workspace.provider_id.as_deref());
        let default_provider_id = self
            .provider_service
            .get_default_provider_id(cli_tool.as_id());
        let providers = self.provider_service.list_providers();
        let provider_plan = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: request.provider_selection,
                requested_provider_id: request.provider_id.as_deref(),
                requested_model_id: request.model_id.as_deref(),
                profile_provider_id,
                profile_model_id,
                workspace_provider_id,
                requested_account_id: request.provider_account_id.as_deref(),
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
        )?;
        let provider_launch_env = self
            .resolve_provider_launch_env(&provider_plan, cli_tool)
            .map_err(AppError::from)?;
        provider_plan.apply_model_adapter_defaults(&mut adapter_options);
        if let Some(model_id) = provider_plan.model_id.as_ref() {
            adapter_options.insert(
                "__ccpanesModelId".to_string(),
                serde_json::Value::String(model_id.clone()),
            );
        } else {
            adapter_options.remove("__ccpanesModelId");
        }
        validate_provider_runtime(&provider_plan, LaunchRuntime::Local, cli_tool)?;
        crate::services::relay_gateway_probe::ensure_relay_gateway_reachable(
            &provider_plan,
            LaunchRuntime::Local,
        )?;

        let adapter = self.cli_registry.get(cli_tool.as_id()).ok_or_else(|| {
            AppError::coded(
                "PI_RPC_ADAPTER_UNAVAILABLE",
                "Pi RPC adapter is not registered",
            )
        })?;
        if !adapter.capabilities().supports_rpc {
            return Err(AppError::coded(
                "PI_RPC_UNSUPPORTED",
                "The registered Pi adapter does not support RPC mode",
            ));
        }

        let mut env = self.settings_service.get_proxy_env_vars();
        // Pi RPC 子进程也是本机构建/搜索的发起方：同一套并行度环境，同一条不覆盖规则。
        let rpc_perf_plan = crate::utils::build_perf_env(
            &self.settings_service.get_settings().performance,
            crate::models::performance_settings::logical_cores(),
            self.app_paths.data_dir(),
            crate::utils::PerfEnvRuntime::Local,
        );
        crate::utils::apply_perf_env(&mut env, &rpc_perf_plan);
        if let Some(extra_env) = request.extra_env.as_ref() {
            for (key, value) in extra_env {
                if Self::is_valid_env_key(key) {
                    env.insert(key.clone(), value.clone());
                } else {
                    warn!("Skipping runner env var with invalid key: {}", key);
                }
            }
        }
        if provider_plan.mode == ProviderMode::Managed {
            Self::clear_managed_pi_environment(&mut env, CliTool::Pi);
        }

        // Pi's adapter owns the exact provider environment. The generic
        // Provider map uses different variables for some providers (notably
        // CODEX_API_KEY for OpenAI), so adding it here would retain unrelated
        // credentials alongside Pi's documented environment variables.
        env.insert(
            "CC_PANES_CLI_TOOL".to_string(),
            cli_tool.as_id().to_string(),
        );
        env.insert("CC_PANES_RUNTIME_KIND".to_string(), "local".to_string());
        env.insert(
            "CC_PANES_PROJECT_PATH".to_string(),
            request.project_path.clone(),
        );
        // Pi RPC 会话也是本机会话：与 PTY 路径同样下发数据目录。
        apply_session_data_dir_env(
            &mut env,
            self.app_paths.data_dir(),
            crate::utils::PerfEnvRuntime::Local,
        );
        if let Some(launch_id) = request
            .launch_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            env.insert("CC_PANES_LAUNCH_ID".to_string(), launch_id.to_string());
        }
        if let Some(workspace_name) = resolved_workspace
            .as_ref()
            .map(|workspace| workspace.name.as_str())
            .or(request.workspace_name.as_deref())
            .filter(|name| !name.trim().is_empty())
        {
            env.insert(
                "CC_PANES_WORKSPACE_NAME".to_string(),
                workspace_name.to_string(),
            );
        }
        if let Some(workspace_path) = resolved_workspace
            .as_ref()
            .and_then(|workspace| workspace.path.as_deref())
            .filter(|path| !path.trim().is_empty())
        {
            env.insert(
                "CC_PANES_WORKSPACE_PATH".to_string(),
                workspace_path.to_string(),
            );
        }

        let resume_id = request.resume_id.as_deref().filter(|id| {
            let trimmed = id.trim();
            !trimmed.is_empty() && trimmed != "new"
        });
        let profile_skill_prompt =
            self.launch_profile_service
                .read()
                .as_ref()
                .and_then(|service| {
                    service.session_skill_prompt_for_profile(resolved_profile.as_ref())
                });
        let append_system_prompt =
            merge_session_prompts([request.append_system_prompt.clone(), profile_skill_prompt]);
        let rpc_launch_session_id = request
            .launch_id
            .clone()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| format!("pi-rpc-{}", Uuid::new_v4()));
        let context = CliAdapterContext {
            // Pi does not consume the CC-Panes session id as an argument. This
            // id only keeps adapter diagnostics distinct before PiRpcService
            // creates its own RPC-session id.
            session_id: rpc_launch_session_id.clone(),
            project_path: request.project_path.clone(),
            workspace_path: request.workspace_path.clone(),
            provider: provider_plan
                .provider
                .clone()
                .map(|provider| to_cli_provider(provider, &provider_launch_env)),
            executable_override: super::launch_options::effective_executable_override(
                resolved_profile.as_ref(),
                provider_plan.provider.as_ref(),
                cli_tool.as_id(),
                self.settings_service
                    .get_settings()
                    .cli_launchers
                    .command_for(cli_tool.as_id()),
            ),
            adapter_options,
            resume_id: resume_id.map(str::to_string),
            issued_session_id: None,
            skip_mcp: true,
            skip_ccpanes_mcp: true,
            // Pi's project trust is controlled by piProjectTrust, not the
            // generic terminal YOLO setting.
            yolo_mode: false,
            append_system_prompt,
            initial_prompt: None,
            orchestrator_port: None,
            orchestrator_token: None,
            launch_id: request.launch_id.clone(),
            data_dir: self.app_paths.data_dir().to_path_buf(),
            shared_mcp_urls: HashMap::new(),
            shared_mcp_stdio: Default::default(),
            shared_mcp_remote: Default::default(),
            hub_covered_mcp_servers: Vec::new(),
            allowed_mcp_server_ids: Vec::new(),
            disable_unlisted_mcp_servers: true,
            skill_mount_paths: Vec::new(),
            workspace_mcp_servers: Default::default(),
        };
        let mut result = adapter.build_command(&context).map_err(AppError::from)?;
        if provider_plan.mode == ProviderMode::Managed {
            if let Some(agent_root) = result
                .env_inject
                .get(cc_cli_adapters::PI_CODING_AGENT_DIR_ENV)
            {
                self.inject_managed_pi_skills(Path::new(agent_root));
            } else {
                warn!("managed Pi RPC launch did not provide an isolated agent root");
            }
        }
        if provider_plan.mode == ProviderMode::Managed {
            result.env_remove.extend(
                managed_provider_conflict_env_keys(cli_tool)
                    .iter()
                    .map(|key| (*key).to_string()),
            );
            result.env_remove.sort();
            result.env_remove.dedup();
        }
        // Adapter-injected values (the selected Pi Provider credentials) have
        // the final precedence, just like the PTY launch path.
        env.extend(result.env_inject);
        // 用户填的环境变量（供应商 + 账号两层）优先于自动生成的。
        env.extend(provider_launch_env.custom_env_map());

        let cwd = request
            .launch_cwd
            .as_deref()
            .or(request.workspace_path.as_deref())
            .unwrap_or(request.project_path.as_str())
            .to_string();
        Ok(PiRpcLaunchSpec {
            command: result.command,
            args: result.args,
            cwd,
            env,
            env_remove: result.env_remove,
            managed_state_cleanup: (provider_plan.mode == ProviderMode::Managed).then(|| {
                PiManagedStateCleanup::new(
                    self.app_paths.data_dir().to_path_buf(),
                    rpc_launch_session_id.clone(),
                )
            }),
        })
    }

    /// Managed-state directory name for the Pi family; `None` for every
    /// other CLI. The name is adapter-owned, so cleanup paths can never be
    /// pointed at a caller-supplied directory.
    pub(super) fn pi_family_managed_state_dir_name(cli_tool: CliTool) -> Option<&'static str> {
        match cli_tool {
            CliTool::Pi => Some(cc_cli_adapters::PI_MANAGED_STATE_DIR_NAME),
            CliTool::Omp => Some(cc_cli_adapters::OMP_MANAGED_STATE_DIR_NAME),
            _ => None,
        }
    }

    /// Pi-family managed Providers own the complete provider environment.
    /// Remove request/shell values for every credential or endpoint variable
    /// the CLI owns before the adapter injects the selected value, so
    /// extra_env cannot bypass the adapter's endpoint and authentication
    /// validation.
    pub(super) fn clear_managed_pi_environment(
        env_vars: &mut HashMap<String, String>,
        cli_tool: CliTool,
    ) {
        for key in managed_provider_conflict_env_keys(cli_tool) {
            env_vars.remove(*key);
        }
    }
}
