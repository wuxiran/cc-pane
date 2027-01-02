//! 启动前的准备：供应商、技能挂载、会话提示词与 MCP 清单。

use super::*;

/// 把解析结果交给适配器：密钥、接口地址、登录目录都来自统一入口
/// （`ProviderService::resolve_launch_env`）已经按账号和目标 CLI 解析好的值，
/// 适配器不再自己从供应商上取。
pub(super) fn to_cli_provider(
    provider: crate::models::provider::Provider,
    launch_env: &ProviderLaunchEnv,
) -> CliProvider {
    CliProvider {
        id: provider.id,
        name: provider.name,
        provider_type: serde_json::to_value(provider.provider_type)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".to_string()),
        api_key: launch_env.api_key.clone(),
        base_url: launch_env.base_url.clone(),
        region: provider.region,
        project_id: provider.project_id,
        aws_profile: provider.aws_profile,
        config_dir: launch_env.config_dir.clone(),
        codex_wire_api: launch_env.codex_wire_api.clone(),
        is_default: provider.is_default,
        disable_telemetry: launch_env.telemetry_opt_out,
    }
}

/// 这次启动实际用的可执行程序覆盖：运行配置 > 供应商 > 全局「CLI 启动命令」，
/// 都没有就用适配器默认命令。
pub(super) fn effective_executable_override(
    profile: Option<&crate::models::LaunchProfile>,
    provider: Option<&crate::models::provider::Provider>,
    cli_tool_id: &str,
    global_override: Option<&str>,
) -> Option<String> {
    profile
        .and_then(|profile| profile.launch_command_for(cli_tool_id))
        .or_else(|| provider.and_then(|provider| provider.launch_command_for(cli_tool_id)))
        .or(global_override)
        .map(str::to_string)
}

pub(super) fn create_session_outcome(
    session_id: String,
    reused_existing: bool,
    provider_plan: &ResolvedProviderPlan,
) -> CreateSessionOutcome {
    CreateSessionOutcome {
        session_id,
        reused_existing,
        resolved_model_id: provider_plan.model_id.clone(),
        resolved_account_id: provider_plan.account_id.clone(),
        resolved_provider_id: provider_plan
            .provider
            .as_ref()
            .map(|provider| provider.id.clone()),
        issued_resume_id: None,
        launch_warnings: Vec::new(),
    }
}

pub(super) fn merge_session_prompts(
    parts: impl IntoIterator<Item = Option<String>>,
) -> Option<String> {
    let merged = parts
        .into_iter()
        .flatten()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if merged.is_empty() {
        None
    } else {
        Some(merged)
    }
}

/// 内置可移植技能 / 工作空间技能是否以会话提示词送达（docs/110 批 1）：adapter **实际没消费**
/// 挂载路径（本机 `skills.mount == None`，或该运行时不经 adapter）且有提示词通道时才回退。
/// 判据读注入描述，不再看投递模式里有没有 Native*；消费了挂载还回退会让同一技能出现两遍。
pub(super) fn uses_portable_skill_session_prompt_fallback(
    registry: &CliToolRegistry,
    cli_tool: CliTool,
    runtime_kind: &str,
) -> bool {
    registry.get(cli_tool.as_id()).is_some_and(|adapter| {
        adapter
            .injection_profile()
            .uses_skill_prompt_fallback(runtime_kind)
    })
}

/// 允许写项目级 MCP 文件的已登记根（docs/110）：本次的项目路径 + 所属工作空间的根目录与其中
/// 未归档的项目。默认工作空间的 path 是数据目录本身，不算项目根。
pub(super) fn registered_mcp_roots(
    project_path: &str,
    workspace: Option<&crate::models::Workspace>,
    data_dir: &Path,
) -> Vec<String> {
    let mut roots = vec![project_path.trim().to_string()];
    if let Some(workspace) = workspace {
        if let Some(path) = workspace
            .path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty() && !Path::new(path).starts_with(data_dir))
        {
            roots.push(path.to_string());
        }
        roots.extend(
            workspace
                .projects
                .iter()
                .filter(|project| project.archived_at.is_none())
                .map(|project| project.path.trim().to_string()),
        );
    }
    roots.retain(|root| !root.is_empty());
    roots.dedup();
    roots
}

/// 本次会话是否挂载 CC-Panes 内置 skill。
///
/// 内置 skill 物化在 `<data_dir>/skills/builtin`，按会话经 CLI 参数挂载
/// （Claude `--plugin-dir` / Codex 项目 `.agents/skills` 链接），**不写用户的 CLI Home**。
/// `LaunchProfileSkillMode::Disabled` 时返回空——此时 adapter 完全不碰 skill 配置。
///
/// 内置技能按单个生效：没选全部时挂 `builtin-sets/<hash>/` 子集，一个都没选则不挂
/// （`builtin_skill_sets::builtin_mount_dir`）。
pub(super) fn skill_mount_paths_for_profile(
    profile: Option<&LaunchProfile>,
    builtin_skills_dir: &std::path::Path,
    workspace_skills_root: Option<&std::path::Path>,
) -> Vec<String> {
    let disabled = profile
        .map(|profile| profile.skill_policy.mode == LaunchProfileSkillMode::Disabled)
        .unwrap_or(false);
    if disabled {
        return Vec::new();
    }
    let mut paths = Vec::new();
    let selection = LaunchProfileService::builtin_skill_selection(profile);
    if let Some(dir) =
        crate::services::builtin_skill_sets::builtin_mount_dir(builtin_skills_dir, &selection)
    {
        paths.push(dir.to_string_lossy().into_owned());
    }
    // Workspace skills ride the same per-session mount; the profile can opt out.
    let include_workspace = profile
        .map(|profile| profile.skill_policy.include_workspace_skills)
        .unwrap_or(true);
    if include_workspace {
        if let Some(root) = workspace_skills_root.filter(|root| root.is_dir()) {
            paths.push(root.to_string_lossy().into_owned());
        }
    }
    paths
}

/// Inline workspace skills for launches whose adapter does not consume the skill mounts but
/// has a session-prompt channel (`InjectionProfile::uses_skill_prompt_fallback`; after docs/110
/// 批 1 that is only non-adapter runtimes such as Grok over WSL). Mount-consuming launches must
/// not get this — they would see every skill twice.
pub(super) fn workspace_skill_session_prompt(
    profile: Option<&LaunchProfile>,
    skills: &[crate::services::ProjectSkillContent],
) -> Option<String> {
    let disabled = profile
        .map(|profile| profile.skill_policy.mode == LaunchProfileSkillMode::Disabled)
        .unwrap_or(false);
    let include_workspace = profile
        .map(|profile| profile.skill_policy.include_workspace_skills)
        .unwrap_or(true);
    if disabled || !include_workspace || skills.is_empty() {
        return None;
    }
    let mut prompt = String::from(
        "<ccpanes-workspace-skills>\n\
         These skills belong to the current CC-Panes workspace. Follow them when they are \
         relevant to the user's request.\n",
    );
    for skill in skills {
        prompt.push_str("\n## ");
        prompt.push_str(&skill.skill.name);
        prompt.push('\n');
        if let Some(description) = skill
            .skill
            .description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            prompt.push_str(description);
            prompt.push_str("\n\n");
        }
        prompt.push_str("Skill directory: ");
        prompt.push_str(&skill.skill.dir_path);
        prompt.push_str("\n\n");
        prompt.push_str(skill.content.trim());
        prompt.push('\n');
    }
    prompt.push_str("</ccpanes-workspace-skills>");
    Some(prompt)
}

/// 本次启动是否把共享 MCP 收成一条 `ccpanes-hub`（docs/113）。启动档选了 hub 投递、MCP 没全关，
/// 且 CLI 描述声明能用 hub、运行时是本机（`InjectionProfile::hub_delivery_supported`）；
/// 任一不满足就回退直连——与前端 `hubDeliverySupported` 同口径。
pub(super) fn launch_uses_mcp_hub(
    profile: Option<&LaunchProfile>,
    injection_profile: &cc_cli_adapters::InjectionProfile,
    runtime_kind: &str,
) -> bool {
    profile.is_some_and(|profile| {
        profile.mcp_policy.delivery == McpDelivery::Hub
            && profile.mcp_policy.mode != LaunchProfileMcpMode::Disabled
    }) && injection_profile.hub_delivery_supported(runtime_kind)
}

pub(super) fn launch_profile_isolates_mcp(profile: Option<&LaunchProfile>) -> bool {
    profile
        .map(|profile| match profile.mcp_policy.mode {
            LaunchProfileMcpMode::Disabled | LaunchProfileMcpMode::Custom => true,
            LaunchProfileMcpMode::Default => {
                !profile.mcp_policy.enabled_server_ids.is_empty()
                    || !profile.mcp_policy.disabled_server_ids.is_empty()
                    || !profile.mcp_policy.include_ccpanes_mcp
                    || !profile.mcp_policy.include_shared_mcp
            }
        })
        .unwrap_or(false)
}

/// 共享 MCP 服务器的原始 stdio 定义（Claude 条目形状，docs/104）。
/// 只认 stdio 的 CLI（jcode）用它绕过 HTTP 桥直接注入源命令；只收本次实际
/// 暴露（出现在 URL 表）的服务器。HTTP 原生型共享服务器没有 stdio 源，不在表中。
/// 这个 CLI 能不能连上这条远程 MCP：transport / 请求头 / 运行时规则全部来自 adapter 的
/// 注入描述（`InjectionProfile::remote_mcp_supported`，docs/110 批 0）。前端读同一份描述置灰。
pub(super) fn remote_mcp_supported(
    remote: &crate::models::shared_mcp::SharedMcpRemote,
    profile: &cc_cli_adapters::InjectionProfile,
    runtime_kind: &str,
) -> bool {
    profile.remote_mcp_supported(&remote.transport, !remote.headers.is_empty(), runtime_kind)
}

pub(super) fn retain_supported_remote_mcp(
    mut urls: HashMap<String, String>,
    shared_mcp_config: &SharedMcpConfig,
    profile: &cc_cli_adapters::InjectionProfile,
    runtime_kind: &str,
) -> HashMap<String, String> {
    urls.retain(|name, _| {
        shared_mcp_config
            .servers
            .get(name)
            .and_then(|server| server.remote.as_ref())
            .is_none_or(|remote| remote_mcp_supported(remote, profile, runtime_kind))
    });
    urls
}

pub(super) fn shared_mcp_remote_specs(
    urls: &HashMap<String, String>,
    shared_mcp_config: &SharedMcpConfig,
) -> std::collections::BTreeMap<String, cc_cli_adapters::RemoteMcpSpec> {
    urls.keys()
        .filter_map(|name| {
            let remote = shared_mcp_config.servers.get(name)?.remote.as_ref()?;
            Some((
                name.clone(),
                cc_cli_adapters::RemoteMcpSpec {
                    transport: remote.transport.clone(),
                    headers: remote
                        .headers
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                },
            ))
        })
        .collect()
}

pub(super) fn shared_mcp_stdio_specs(
    urls: &HashMap<String, String>,
    shared_mcp_config: &SharedMcpConfig,
) -> std::collections::BTreeMap<String, serde_json::Value> {
    urls.keys()
        .filter_map(|name| {
            let server = shared_mcp_config.servers.get(name)?;
            if server.remote.is_some() {
                return None;
            }
            Some((
                name.clone(),
                serde_json::json!({
                    "command": server.command,
                    "args": server.args,
                    "env": server.env,
                }),
            ))
        })
        .collect()
}

/// Server names this launch may keep. `workspace_mcp_server_names` (workspace layer +
/// project overlay, docs/98) follow the same enabled/disabled id rules as shared servers:
/// Default mode keeps all but `disabled_server_ids`, Custom keeps only `enabled_server_ids`.
pub(super) fn allowed_mcp_server_ids_for_profile(
    profile: Option<&LaunchProfile>,
    shared_mcp_config: &SharedMcpConfig,
    workspace_mcp_server_names: &[String],
) -> Vec<String> {
    let Some(profile) = profile else {
        return Vec::new();
    };
    if profile.mcp_policy.mode == LaunchProfileMcpMode::Disabled {
        return Vec::new();
    }

    let mut allowed = HashSet::new();
    if profile.mcp_policy.include_ccpanes_mcp {
        allowed.insert("ccpanes".to_string());
    }

    if profile.mcp_policy.mode == LaunchProfileMcpMode::Default {
        let disabled = profile
            .mcp_policy
            .disabled_server_ids
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        allowed.extend(
            workspace_mcp_server_names
                .iter()
                .filter(|name| !disabled.contains(name.as_str()))
                .cloned(),
        );
    } else {
        // Custom: explicit opt-in by name, independent of the shared-MCP switch.
        allowed.extend(
            profile
                .mcp_policy
                .enabled_server_ids
                .iter()
                .filter(|id| workspace_mcp_server_names.contains(id))
                .cloned(),
        );
    }

    if profile.mcp_policy.include_shared_mcp {
        match profile.mcp_policy.mode {
            LaunchProfileMcpMode::Custom => {
                allowed.extend(profile.mcp_policy.enabled_server_ids.iter().cloned());
            }
            LaunchProfileMcpMode::Default => {
                let disabled = profile
                    .mcp_policy
                    .disabled_server_ids
                    .iter()
                    .map(String::as_str)
                    .collect::<HashSet<_>>();
                allowed.extend(
                    shared_mcp_config
                        .servers
                        .keys()
                        .filter(|name| !disabled.contains(name.as_str()))
                        .cloned(),
                );
                allowed.extend(profile.mcp_policy.enabled_server_ids.iter().cloned());
            }
            LaunchProfileMcpMode::Disabled => {}
        }
    }

    let mut allowed = allowed.into_iter().collect::<Vec<_>>();
    allowed.sort();
    allowed
}

pub(super) fn selected_shared_mcp_config_toml_for_codex(
    allowed_mcp_server_ids: &[String],
    shared_mcp_config: &SharedMcpConfig,
) -> String {
    let allowed = allowed_mcp_server_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let mut servers = toml::map::Map::new();

    for (name, config) in &shared_mcp_config.servers {
        if !allowed.contains(name.as_str()) || config.remote.is_some() {
            continue;
        }

        let mut server = toml::map::Map::new();
        server.insert(
            "command".to_string(),
            toml::Value::String(config.command.clone()),
        );
        server.insert(
            "args".to_string(),
            toml::Value::Array(
                config
                    .args
                    .iter()
                    .cloned()
                    .map(toml::Value::String)
                    .collect(),
            ),
        );
        if !config.env.is_empty() {
            let env = config
                .env
                .iter()
                .map(|(key, value)| (key.clone(), toml::Value::String(value.clone())))
                .collect::<toml::map::Map<_, _>>();
            server.insert("env".to_string(), toml::Value::Table(env));
        }
        servers.insert(name.clone(), toml::Value::Table(server));
    }

    if servers.is_empty() {
        return String::new();
    }

    let mut root = toml::map::Map::new();
    root.insert("mcp_servers".to_string(), toml::Value::Table(servers));
    toml::to_string_pretty(&toml::Value::Table(root)).unwrap_or_default()
}

impl TerminalService {
    pub(super) fn resolve_effective_shared_mcp_urls(
        &self,
        shared_mcp_service: Option<&crate::services::SharedMcpService>,
        launch_profile_id: Option<&str>,
        resolved_workspace: Option<&crate::models::Workspace>,
        cli_tool: CliTool,
        runtime_kind: &str,
        effective_skip_mcp: bool,
    ) -> HashMap<String, String> {
        if effective_skip_mcp {
            return HashMap::new();
        }

        // daemon 模式下 running map 恒空（server 子进程归 app 所有），
        // 真值由 control 通道推送。override 存在即优先；None 才回落原路径。
        let shared_mcp_urls = match self.shared_mcp_url_override.read().clone() {
            Some(pushed) => pushed,
            None => shared_mcp_service
                .map(|svc| svc.get_running_servers_urls())
                .unwrap_or_default(),
        };
        self.launch_profile_service
            .read()
            .as_ref()
            .map(|svc| {
                svc.resolve_shared_mcp_urls_for_profile(
                    launch_profile_id,
                    resolved_workspace,
                    Some(cli_tool.as_id()),
                    Some(runtime_kind),
                    shared_mcp_urls.clone(),
                )
            })
            .unwrap_or(shared_mcp_urls)
    }

    /// 资源库技能原生挂载（docs/109 第 2 批 D）。不可挂载（规则见
    /// `library_skill_sets::library_skills_mountable`）或物化失败时返回 `None`，
    /// 调用方据此把技能内联进提示词。
    pub(super) fn library_skill_mount(
        &self,
        cli_tool: CliTool,
        runtime_kind: &str,
        profile: Option<&LaunchProfile>,
    ) -> Option<crate::services::library_skill_sets::LibrarySkillMount> {
        use crate::services::library_skill_sets::{library_mount_dir, library_skills_mountable};
        let injection = self.cli_registry.get(cli_tool.as_id())?.injection_profile();
        if !library_skills_mountable(&injection, runtime_kind) {
            return None;
        }
        let selected = self
            .launch_profile_service
            .read()
            .as_ref()
            .map(|svc| svc.session_library_skills(profile))
            .unwrap_or_default();
        if selected.is_empty() {
            return None;
        }
        library_mount_dir(&self.app_paths.skills_dir(), &selected)
    }

    pub(super) fn portable_bundled_skill_prompt(
        &self,
        cli_tool: CliTool,
        runtime_kind: &str,
        profile: Option<&LaunchProfile>,
        ccpanes_mcp_available: bool,
    ) -> Option<String> {
        if !uses_portable_skill_session_prompt_fallback(&self.cli_registry, cli_tool, runtime_kind)
        {
            return None;
        }
        let skill_names = LaunchProfileService::bundled_skill_names_for_session_prompt(profile);
        if skill_names.is_empty() {
            return None;
        }
        let templates_dir = self.effective_sidecar_resource_dir().map(|resource_dir| {
            resource_dir
                .join("resources")
                .join("claude-bundle")
                .join("default-skills")
        })?;
        if !templates_dir.join("manifest.json").is_file() {
            debug!(
                path = %templates_dir.display(),
                "portable bundled Skill session fallback unavailable: manifest is missing"
            );
            return None;
        }
        let adapter_supports_mcp = self
            .cli_registry
            .get(cli_tool.as_id())
            .is_some_and(|adapter| adapter.capabilities().supports_mcp);
        DefaultSkillService::new(templates_dir)
            .portable_session_prompt(&skill_names, ccpanes_mcp_available && adapter_supports_mcp)
    }

    /// 托管模式下解析这次启动的供应商环境变量；原生模式返回空。
    /// 密钥读不到时返回带错误码的错误，不会带着空密钥启动。
    pub(super) fn resolve_provider_launch_env(
        &self,
        plan: &ResolvedProviderPlan,
        cli_tool: CliTool,
    ) -> Result<ProviderLaunchEnv> {
        match plan.provider.as_ref() {
            Some(provider) => self.provider_service.resolve_launch_env_with(
                provider,
                plan.account_id.as_deref(),
                cli_tool.as_id(),
                crate::services::LaunchEnvOptions::from_privacy(
                    &self.settings_service.get_settings().privacy,
                ),
            ),
            None => Ok(ProviderLaunchEnv::default()),
        }
    }

    /// 这次启动会用到的钥匙串条目（条目名 → 明文），不创建会话。
    ///
    /// 桌面主程序在把创建请求发给 daemon 之前调用它，把读出的密钥推给 daemon 的内存
    /// （和 SSH 密码同一条路）：daemon 是另一个可执行文件，自己读钥匙串会弹系统授权框。
    /// 解析规则与 `create_session` 完全一致（请求 → 运行配置 → 工作空间 → 默认）。
    ///
    /// 返回 `None` = 这次不是托管启动（原生模式，或配置有错——真正的错误留给创建流程去报）；
    /// `Some(entries)` = 托管启动，`entries` 可能为空（登录账号、文件回退都不需要推）。
    pub fn launch_provider_secret_entries(
        &self,
        request: &CreateSessionRequest,
    ) -> Result<Option<HashMap<String, String>>> {
        let Some(plan) = self.resolve_request_provider_plan(request) else {
            return Ok(None);
        };
        match plan.provider.as_ref() {
            Some(provider) => self
                .provider_service
                .launch_secret_entries(provider, plan.account_id.as_deref())
                .map(Some),
            None => Ok(None),
        }
    }

    /// 按创建请求解析供应商计划（请求 → 运行配置 → 工作空间 → 默认），不读钥匙串、不建会话。
    /// 配置有错时返回 `None`（真正的错误留给创建流程去报）。
    pub(super) fn resolve_request_provider_plan(
        &self,
        request: &CreateSessionRequest,
    ) -> Option<ResolvedProviderPlan> {
        let cli_tool = request.effective_cli_tool();
        let runtime_kind = if request.ssh.is_some() {
            "ssh"
        } else if request.wsl.is_some() {
            "wsl"
        } else {
            "local"
        };
        let workspace = request.workspace_name.as_deref().and_then(|name| {
            self.workspace_service
                .read()
                .as_ref()
                .and_then(|service| service.get_workspace(name).ok())
        });
        let profile = self
            .launch_profile_service
            .read()
            .as_ref()
            .and_then(|service| {
                service
                    .resolve_launch_profile_with_diagnostic(
                        request.launch_profile_id.as_deref(),
                        workspace.as_ref(),
                        None,
                        Some(cli_tool.as_id()),
                        Some(runtime_kind),
                    )
                    .0
            });
        let mut adapter_options = profile
            .as_ref()
            .map(|profile| profile.adapter_options.clone())
            .unwrap_or_default();
        if let Some(request_options) = request.adapter_options.as_ref() {
            adapter_options.extend(request_options.clone());
        }
        let default_provider_id = self
            .provider_service
            .get_default_provider_id(cli_tool.as_id());
        let providers = self.provider_service.list_providers();
        let Ok(plan) = resolve_provider_plan(
            ProviderResolutionInput {
                cli_tool,
                selection: request.provider_selection,
                requested_provider_id: request.provider_id.as_deref(),
                requested_model_id: request.model_id.as_deref(),
                profile_provider_id: profile
                    .as_ref()
                    .and_then(|profile| profile.provider_id.as_deref()),
                profile_model_id: profile
                    .as_ref()
                    .and_then(|profile| profile.model_id.as_deref()),
                workspace_provider_id: workspace
                    .as_ref()
                    .and_then(|workspace| workspace.provider_id.as_deref()),
                requested_account_id: request.provider_account_id.as_deref(),
                profile_account_id: profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: workspace
                    .as_ref()
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id: default_provider_id.as_deref(),
                adapter_options: Some(&adapter_options),
            },
            &providers,
            &self.cli_registry,
        ) else {
            return None;
        };
        Some(plan)
    }

    pub(super) fn resume_id_strategy(
        &self,
        cli_tool: CliTool,
    ) -> cc_cli_adapters::ResumeIdStrategy {
        self.cli_registry
            .get(cli_tool.as_id())
            .map_or(cc_cli_adapters::ResumeIdStrategy::Unsupported, |adapter| {
                adapter.resume_id_strategy()
            })
    }

    /// 新会话是否由 CC-Panes 预发确定性 session id：由 adapter 的
    /// `resume_id_strategy` 决定（claude/grok 发号），resume 场景不发号。
    ///
    /// 策略在该运行时无效时也不发：SSH 远端命令不带这个 id，记进历史只会是一个不存在的会话。
    pub(super) fn should_issue_session_id(
        registry: &CliToolRegistry,
        cli_tool: CliTool,
        runtime_kind: &str,
        resume_id: Option<&str>,
    ) -> bool {
        resume_id.is_none()
            && registry.get(cli_tool.as_id()).is_some_and(|adapter| {
                let strategy = adapter.resume_id_strategy();
                strategy.is_issued() && strategy.runtimes().supports(runtime_kind)
            })
    }

    /// 生成 Spec 注入 prompt（终端启动时调用）
    /// 成功时先 sync_tasks → 返回提示文本；失败时返回 None（不阻塞启动）
    pub(super) fn generate_spec_prompt(&self, project_path: &str) -> Option<String> {
        let spec_svc = self.spec_service.lock().ok()?.as_ref()?.clone();

        // 先同步 Tasks 段
        if let Some(active) = spec_svc
            .list_specs(project_path, Some(crate::models::spec::SpecStatus::Active))
            .ok()
            .and_then(|specs| specs.into_iter().next())
        {
            if let Err(e) = spec_svc.sync_tasks(project_path, &active.id) {
                warn!("[spec] sync_tasks failed before prompt injection: {}", e);
            }
        }

        match spec_svc.get_active_spec_summary(project_path) {
            Ok(Some(summary)) => {
                let prompt = format!(
                    "This project has an active spec: \"{}\". Read the spec file at: {} ({}). \
                     Update task checkboxes in the spec file as you complete them.",
                    summary.title, summary.file_path, summary.tasks_summary,
                );
                info!("[spec] Injecting spec prompt for project: {}", project_path);
                Some(prompt)
            }
            Ok(None) => None,
            Err(e) => {
                warn!("[spec] get_active_spec_summary failed: {}", e);
                None
            }
        }
    }
}
