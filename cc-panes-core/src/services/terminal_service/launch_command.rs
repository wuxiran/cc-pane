//! 按运行环境（SSH / WSL / 本机）拼出要启动的命令。

use super::*;
use std::collections::BTreeMap;

/// 一次启动里已经解析好的只读输入，三种运行环境共用。
#[derive(Clone, Copy)]
pub(super) struct LaunchInputs<'a> {
    pub(super) scope: LaunchScope<'a>,
    pub(super) initial_prompt: Option<&'a str>,
    pub(super) session_id: &'a String,
    pub(super) issued_session_id: &'a Option<String>,
    pub(super) shell_id: &'a Option<String>,
    pub(super) workspace_skill_mount_root: &'a Option<PathBuf>,
    pub(super) library_skill_mount:
        &'a Option<crate::services::library_skill_sets::LibrarySkillMount>,
    pub(super) provider: &'a Option<CliProvider>,
    pub(super) provider_plan: &'a ResolvedProviderPlan,
    pub(super) provider_vars: &'a HashMap<String, String>,
    pub(super) provider_custom_vars: &'a HashMap<String, String>,
    pub(super) provider_conflict_env_remove: &'a [String],
    pub(super) launch_append_system_prompt: &'a Option<String>,
    pub(super) effective_yolo_mode: bool,
    pub(super) sync_project_hooks: bool,
    pub(super) effective_skip_mcp: bool,
    pub(super) effective_skip_ccpanes_mcp: bool,
    pub(super) wsl_skip_mcp: bool,
    pub(super) injection_profile: &'a cc_cli_adapters::InjectionProfile,
    pub(super) orchestrator_info_for_launch: &'a Option<OrchestratorInfo>,
    pub(super) shared_mcp_config: &'a SharedMcpConfig,
    pub(super) effective_shared_mcp_urls: &'a HashMap<String, String>,
    pub(super) shared_mcp_stdio: &'a BTreeMap<String, serde_json::Value>,
    pub(super) shared_mcp_remote: &'a BTreeMap<String, cc_cli_adapters::RemoteMcpSpec>,
    pub(super) workspace_mcp_servers: &'a BTreeMap<String, serde_json::Value>,
    pub(super) allowed_mcp_server_ids: &'a Vec<String>,
    pub(super) disable_unlisted_mcp_servers: bool,
    pub(super) selected_mcp_config_toml: &'a str,
    /// 调用方附加的 HTTP MCP：在 Hub 收拢之后并进共享远程映射，不经 Hub。
    pub(super) extra_mcp: &'a ExtraMcpInjection,
}

/// 交给 PTY 的命令，以及启动后还要用到的解析结果。
#[derive(Default)]
pub(super) struct LaunchCommand {
    pub(super) cwd: PathBuf,
    pub(super) command: String,
    pub(super) args: Vec<String>,
    pub(super) env_remove: Vec<String>,
    /// 只有本机 CLI 启动才有值。
    pub(super) launch_env: Option<SessionLaunchEnv>,
    /// 应用内 SSH2 通道要执行的远端命令与带外环境变量；其余情况为空。
    pub(super) ssh_remote_command: Option<(String, Vec<(String, String)>)>,
    pub(super) wsl: WslLaunchOutcome,
    /// 适配器推的非致命启动提示（`launch_notices`）的文字，随创建结果回给启动方
    /// （dispatch_task 的 `launchWarnings`）。只有本机启动经适配器。
    pub(super) launch_warnings: Vec<String>,
}

/// 只有 WSL 启动才有值。
#[derive(Default)]
pub(super) struct WslLaunchOutcome {
    pub(super) rollout_cwd: Option<String>,
    /// W6：WSL 配额（systemd scope / nice）的结果，spawn 后覆盖 wsl.exe 那个 Job 的结果。
    pub(super) scope_outcome: Option<PolicyOutcome>,
    /// W6：Applied 时实际下发的配额摘要（`CPUWeight=20, MemoryHigh=25%`），进 reason。
    pub(super) scope_summary: Option<String>,
    /// 实际启动所用的发行版：请求里 `wsl.distro` 为空时回退默认发行版，解析结果只在
    /// resolve_wsl_launch 里。此前所有事件/记录都直接取请求值，默认发行版启动的
    /// launch_history.wsl_distro 与 status 事件的 wslDistro 恒为 null。
    pub(super) distro: Option<String>,
    pub(super) pi_state_cleanup: Option<WslManagedPiStateCleanup>,
}

impl TerminalService {
    /// SSH：应用内 SSH2 通道，或回退到系统 ssh。
    pub(super) fn ssh_launch_command(
        &self,
        ssh_info: &SshConnectionInfo,
        inputs: LaunchInputs<'_>,
        env_vars: &HashMap<String, String>,
        adapter_options: &HashMap<String, serde_json::Value>,
    ) -> Result<LaunchCommand> {
        let LaunchInputs {
            scope,
            initial_prompt,
            session_id,
            provider,
            provider_plan,
            provider_vars,
            launch_append_system_prompt,
            effective_yolo_mode,
            ..
        } = inputs;
        let LaunchScope {
            launch_cwd,
            cli_tool,
            resume_id,
            ..
        } = scope;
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
                    adapter_options,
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
            session_id,
            &remote_launch,
            adapter,
            provider_vars,
            provider.as_ref(),
            effective_yolo_mode,
            env_vars,
            embedded,
            adapter_options,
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
        Ok(LaunchCommand {
            cwd: home,
            command: cmd,
            args: cmd_args,
            ssh_remote_command: embedded.then_some((remote_command, ssh_secret_env)),
            ..Default::default()
        })
    }

    /// WSL：经 `wsl.exe` 启动发行版内的 CLI。
    pub(super) fn wsl_launch_command(
        &self,
        wsl_info: &WslLaunchInfo,
        inputs: LaunchInputs<'_>,
        env_vars: &mut HashMap<String, String>,
        adapter_options: &mut HashMap<String, serde_json::Value>,
    ) -> Result<LaunchCommand> {
        let LaunchInputs {
            scope,
            initial_prompt,
            session_id,
            issued_session_id,
            workspace_skill_mount_root,
            provider,
            provider_plan,
            provider_vars,
            provider_conflict_env_remove,
            launch_append_system_prompt,
            effective_yolo_mode,
            sync_project_hooks,
            wsl_skip_mcp,
            injection_profile,
            effective_shared_mcp_urls,
            shared_mcp_remote,
            workspace_mcp_servers,
            allowed_mcp_server_ids,
            disable_unlisted_mcp_servers,
            selected_mcp_config_toml,
            extra_mcp,
            ..
        } = inputs;
        let LaunchScope {
            launch_id,
            project_path,
            workspace_path,
            launch_cwd,
            cli_tool,
            resume_id,
            resolved_profile,
            workspace_skill_name,
            ..
        } = scope;
        // 调用方附加的 HTTP MCP（resolve 时已按 CLI × 运行时过滤）和共享 MCP 走同一份映射；
        // 请求头只有 Claude 的每会话文件带得上。
        let mut wsl_allowed_mcp_server_ids = allowed_mcp_server_ids.clone();
        let mut wsl_shared_mcp_urls = effective_shared_mcp_urls.clone();
        let mut wsl_shared_mcp_remote = shared_mcp_remote.clone();
        extra_mcp.merge_into(
            &mut wsl_shared_mcp_urls,
            &mut wsl_shared_mcp_remote,
            disable_unlisted_mcp_servers.then_some(&mut wsl_allowed_mcp_server_ids),
        );
        let effective_shared_mcp_urls = &wsl_shared_mcp_urls;
        let allowed_mcp_server_ids = &wsl_allowed_mcp_server_ids;
        let mut outcome = WslLaunchOutcome::default();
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
        strip_wsl_proxy_env_vars(env_vars);
        let mut resolved_wsl = self.resolve_wsl_launch(wsl_info, session_id)?;
        outcome.scope_outcome = resolved_wsl.scope_outcome.clone();
        outcome.scope_summary = resolved_wsl.scope_summary.clone();
        outcome.distro = Some(resolved_wsl.distro.clone());
        // hook 的 session-started 上报从这个变量取 wslDistro；上面按请求值写入的
        // 那份在默认发行版时根本没写，这里用解析结果覆盖/补上。
        env_vars.insert(
            "CC_PANES_WSL_DISTRO".to_string(),
            resolved_wsl.distro.clone(),
        );
        if let Some(cwd) = launch_cwd {
            self.apply_wsl_launch_cwd(&mut resolved_wsl, cwd)?;
            outcome.rollout_cwd = resolved_wsl.launch_cwd.clone();
        }
        let wsl_mcp_proxy_enabled = !wsl_skip_mcp
            && cc_cli_adapters::mcp_proxy_invocation_from_options(
                adapter_options,
                self.app_paths.data_dir(),
                launch_id,
            )
            .is_some();
        if wsl_mcp_proxy_enabled {
            wsl_mcp_proxy::configure_interop_command(
                adapter_options,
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

        // 工作空间层里能进 WSL 的部分：MCP（按启动档 allowed 过滤）+ skill 目录（/mnt 路径）。
        let wsl_workspace_injection = wsl_codex::WslWorkspaceInjection::build(
            workspace_mcp_servers,
            allowed_mcp_server_ids,
            disable_unlisted_mcp_servers,
            &skill_mount_paths_for_profile(
                resolved_profile.as_ref(),
                &self.app_paths.builtin_skills_dir(),
                workspace_skill_mount_root.as_deref(),
            ),
            workspace_skill_mount_root.as_deref(),
            workspace_skill_name,
        )
        .with_claude_context(
            wsl_shared_mcp_remote,
            self.wsl_host_stdio_runner(injection_profile),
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
                        session_id,
                        &resolved_wsl,
                        env_vars,
                        wsl_skip_mcp,
                    )?;
                }
                self.build_wsl_command(
                    &resolved_wsl,
                    session_id,
                    env_vars,
                    provider_vars,
                    provider.as_ref(),
                    resume_id,
                    launch_append_system_prompt.as_deref(),
                    initial_prompt,
                    wsl_skip_mcp,
                    effective_shared_mcp_urls,
                    allowed_mcp_server_ids,
                    disable_unlisted_mcp_servers,
                    selected_mcp_config_toml,
                    effective_yolo_mode,
                    adapter_options,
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
                session_id,
                env_vars,
                provider_vars,
                provider.as_ref(),
                resume_id,
                issued_session_id.as_deref(),
                launch_append_system_prompt.as_deref(),
                initial_prompt,
                wsl_skip_mcp,
                effective_yolo_mode,
                adapter_options,
                effective_shared_mcp_urls,
                &wsl_workspace_injection,
            )?,
        };

        if matches!(cli_tool, CliTool::Pi | CliTool::Omp)
            && provider_plan.mode == ProviderMode::Managed
        {
            outcome.pi_state_cleanup = Some(WslManagedPiStateCleanup::new(
                &resolved_wsl,
                session_id,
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

        Ok(LaunchCommand {
            cwd,
            command: cmd,
            args: cmd_args,
            env_remove,
            launch_env: None,
            ssh_remote_command: None,
            wsl: outcome,
            launch_warnings: Vec::new(),
        })
    }

    /// 本机：经适配器生成命令。
    pub(super) fn local_launch_command(
        &self,
        inputs: LaunchInputs<'_>,
        env_vars: &mut HashMap<String, String>,
        adapter_options: &HashMap<String, serde_json::Value>,
    ) -> Result<LaunchCommand> {
        let LaunchInputs {
            scope,
            initial_prompt,
            session_id,
            issued_session_id,
            shell_id,
            workspace_skill_mount_root,
            library_skill_mount,
            provider,
            provider_plan,
            provider_vars,
            provider_custom_vars,
            provider_conflict_env_remove,
            launch_append_system_prompt,
            effective_yolo_mode,
            sync_project_hooks,
            effective_skip_mcp,
            effective_skip_ccpanes_mcp,
            injection_profile,
            orchestrator_info_for_launch,
            shared_mcp_config,
            effective_shared_mcp_urls,
            shared_mcp_stdio,
            shared_mcp_remote,
            workspace_mcp_servers,
            allowed_mcp_server_ids,
            disable_unlisted_mcp_servers,
            extra_mcp,
            ..
        } = inputs;
        let mut launch_warnings = Vec::new();
        let LaunchScope {
            launch_id,
            project_path,
            workspace_path,
            launch_cwd,
            local_cwd,
            cli_tool,
            resume_id,
            runtime_kind,
            resolved_profile,
            resolved_workspace,
            ..
        } = scope;
        // Only the process cwd changes; project/workspace identity and add-dir stay intact.
        let cwd = PathBuf::from(local_cwd);

        let cli_tool_id = cli_tool.as_id();

        // 命令：根据 cli_tool 分发（通过 Registry 适配器层）
        let mut launch_env = None;
        let (cmd, cmd_args, cmd_env_remove) = if cli_tool_id == "none" {
            let (c, shell_args) = resolve_shell(shell_id.as_deref());
            // 纯 shell 标签页注入 OSC 133/7 集成脚本（失败时透传）
            let (c, shell_args) =
                shell_integration::apply(self.app_paths.data_dir(), c, shell_args, env_vars);
            (c, shell_args, vec![])
        } else {
            let adapter = self
                .cli_registry
                .get(cli_tool_id)
                .ok_or_else(|| anyhow!("Unknown CLI tool: {}", cli_tool_id))?;

            let hooks_project_path = workspace_path.unwrap_or(project_path);
            scope.stage(Some(session_id), "launch.project_hooks.begin", "started");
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
            scope.stage(
                Some(session_id),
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
            // 会话索引给的 transcript 位置只给下面的 resume 对齐用，不交给适配器。
            let resume_transcript_hint = local_adapter_options
                .remove(cc_cli_adapters::RESUME_TRANSCRIPT_HINT_OPTION)
                .and_then(|value| value.as_str().map(PathBuf::from));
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
            // 会话环境变量（供应商 / 账号 / 本次请求）可以改 CLI 主目录，适配器找用户级配置时要跟着走。
            local_adapter_options.remove(cc_cli_adapters::SESSION_HOME_OPTION);
            if let Some(home) = crate::models::provider::login_dir_env_var(cli_tool_id)
                .and_then(|name| {
                    provider_custom_vars
                        .get(name)
                        .or_else(|| env_vars.get(name))
                })
                .filter(|home| !home.trim().is_empty())
            {
                local_adapter_options.insert(
                    cc_cli_adapters::SESSION_HOME_OPTION.to_string(),
                    serde_json::Value::String(home.trim().to_string()),
                );
            }
            // 有的 CLI 订阅额度只出现在 statusLine 的 stdin 里（issue #62），给它的本机会话挂上
            // hook 的 statusline 子命令；找不到 hook 就不挂，用户原来的状态栏不受影响。
            local_adapter_options.remove(cc_cli_adapters::CLAUDE_STATUSLINE_HOOK_OPTION);
            if adapter.reports_quota_through_statusline() {
                match crate::services::ProjectCliHooksService::get_hook_binary_path() {
                    Ok(path) => {
                        local_adapter_options.insert(
                            cc_cli_adapters::CLAUDE_STATUSLINE_HOOK_OPTION.to_string(),
                            serde_json::Value::String(path.to_string_lossy().into_owned()),
                        );
                    }
                    Err(error) => warn!(
                        session_id = %session_id,
                        %error,
                        "create_session: cc-panes-cli-hook binary not found; Claude quota statusLine skipped"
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
                    serde_json::to_value(provider_vars)?,
                );
                if !provider_custom_vars.is_empty() {
                    local_adapter_options.insert(
                        cc_cli_adapters::MANAGED_PROVIDER_CUSTOM_ENV_OPTION.to_string(),
                        serde_json::to_value(provider_custom_vars)?,
                    );
                }
            }

            // docs/113：启动档选了 hub 投递且这次组合支持时，把共享 MCP 收成一条 ccpanes-hub
            let hub_injection =
                launch_uses_mcp_hub(resolved_profile.as_ref(), injection_profile, runtime_kind)
                    .then(|| {
                        let info = orchestrator_info_for_launch.as_ref()?;
                        crate::services::mcp_hub::apply_hub_injection(
                            effective_shared_mcp_urls,
                            shared_mcp_config,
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
                None => (effective_shared_mcp_urls.clone(), Vec::new()),
            };
            let mut shared_mcp_urls = shared_mcp_urls;
            let mut shared_mcp_stdio = shared_mcp_stdio.clone();
            let mut shared_mcp_remote = shared_mcp_remote.clone();
            shared_mcp_stdio.retain(|name, _| shared_mcp_urls.contains_key(name));
            shared_mcp_remote.retain(|name, _| shared_mcp_urls.contains_key(name));
            // 调用方附加的 HTTP MCP 在 Hub 收拢之后再并进来：它们不是共享库里的 server，不走 Hub。
            let mut allowed_mcp_server_ids = allowed_mcp_server_ids.clone();
            extra_mcp.merge_into(
                &mut shared_mcp_urls,
                &mut shared_mcp_remote,
                disable_unlisted_mcp_servers.then_some(&mut allowed_mcp_server_ids),
            );

            let executable_override = super::launch_options::effective_executable_override(
                resolved_profile.as_ref(),
                provider_plan.provider.as_ref(),
                cli_tool_id,
                self.settings_service
                    .get_settings()
                    .cli_launchers
                    .command_for(cli_tool_id),
            );
            let ctx = CliAdapterContext {
                session_id: session_id.clone(),
                project_path: project_path.to_string(),
                workspace_path: workspace_path.map(|s| s.to_string()),
                provider: provider.clone(),
                executable_override: executable_override.clone(),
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

            scope.stage(Some(session_id), "launch.config.begin", "started");
            let mut result = adapter.build_command(&ctx)?;
            for notice in cc_cli_adapters::launch_notices::take(session_id) {
                launch_warnings.push(notice.message.clone());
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
            scope.stage(Some(session_id), "launch.config.end", "ok");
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
            scope.stage(Some(session_id), "launch.executable.resolved", "ok");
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
            let mut resumed_by_path = false;
            if cc_cli_adapters::resume_needs_local_transcript_for(cli_tool.as_id()) {
                if let Some(resume_id) = resume_id.map(str::trim).filter(|id| !id.is_empty()) {
                    resumed_by_path = executable_override.is_some()
                        && super::resume_transcript::resume_wrapper_by_path(
                            &mut result.args,
                            resume_id,
                            resume_transcript_hint.as_deref(),
                            &crate::services::claude_account_migration::lookup_projects_roots(),
                        );
                    if resumed_by_path {
                        info!(session_id = %session_id, resume_id = %resume_id, "claude resume: custom launcher, resuming by transcript path");
                    } else {
                        self.align_claude_resume_transcript(
                            session_id,
                            launch_id,
                            resume_id,
                            env_vars,
                            &result.env_remove,
                            resume_transcript_hint.as_deref(),
                        );
                    }
                }
            }
            launch_env = SessionLaunchEnv::for_local(
                cli_tool_id,
                executable_override.as_deref(),
                &result.command,
                env_vars,
                &result.env_remove,
            )
            .map(|info| info.with_resumed_by_path(resumed_by_path));
            (result.command, result.args, result.env_remove)
        };
        Ok(LaunchCommand {
            cwd,
            command: cmd,
            args: cmd_args,
            env_remove: cmd_env_remove,
            launch_env,
            launch_warnings,
            ..Default::default()
        })
    }
}
