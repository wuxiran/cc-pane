//! 启动配置 / runtime config / CLI launcher：MCP 工具（`launch_profile_tool_router`）、
//! `McpToolHandler` 上的 `*_impl` 实现与配置解析辅助函数。
use super::*;

pub(super) fn parse_runtime_mcp_mode(
    mode: Option<&str>,
) -> std::result::Result<LaunchProfileMcpMode, String> {
    match mode.unwrap_or("default") {
        "default" => Ok(LaunchProfileMcpMode::Default),
        "custom" => Ok(LaunchProfileMcpMode::Custom),
        "disabled" => Ok(LaunchProfileMcpMode::Disabled),
        other => Err(format!("Unknown mcpPolicy.mode '{}'", other)),
    }
}

pub(super) fn parse_runtime_skill_mode(
    mode: Option<&str>,
) -> std::result::Result<LaunchProfileSkillMode, String> {
    match mode.unwrap_or("core") {
        "core" => Ok(LaunchProfileSkillMode::Core),
        "custom" => Ok(LaunchProfileSkillMode::Custom),
        "disabled" => Ok(LaunchProfileSkillMode::Disabled),
        other => Err(format!("Unknown skillPolicy.mode '{}'", other)),
    }
}

pub(super) fn parse_bridge_mode(mode: Option<&str>) -> std::result::Result<BridgeMode, String> {
    match mode.unwrap_or("mcp-proxy") {
        "mcp-proxy" | "mcpProxy" => Ok(BridgeMode::McpProxy),
        "native-http" | "nativeHttp" => Ok(BridgeMode::NativeHttp),
        other => Err(format!("Unknown sharedMcpServers[].bridgeMode '{}'", other)),
    }
}

pub(super) fn trim_optional_string(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub(super) fn required_trimmed(value: &str, field: &str) -> std::result::Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(format!("{} cannot be empty", field))
    } else {
        Ok(trimmed.to_string())
    }
}

pub(super) fn normalize_cli_launcher_tool_id(
    cli_tool_id: &str,
    supported_ids: &[String],
) -> std::result::Result<String, String> {
    let cli_tool_id = cli_tool_id.trim().to_ascii_lowercase();
    if cli_tool_id.is_empty() {
        return Err("cliToolId cannot be empty".to_string());
    }
    if cli_tool_id == CliTool::None.as_id() {
        return Err("cliToolId 'none' does not have a launcher command".to_string());
    }
    if !supported_ids.iter().any(|id| id == &cli_tool_id) {
        return Err(format!(
            "Unknown cliToolId '{}'; supported values: {}",
            cli_tool_id,
            supported_ids.join(", ")
        ));
    }
    Ok(cli_tool_id)
}

pub(super) fn normalize_cli_launcher_override_command(
    command: &str,
) -> std::result::Result<Option<String>, String> {
    let command = normalize_cli_command(command).trim();
    if command.is_empty() {
        return Ok(None);
    }
    if command.contains('\n') || command.contains('\r') {
        return Err("CLI launcher command cannot contain newlines".to_string());
    }
    if command.chars().count() > 1024 {
        return Err("CLI launcher command is too long (max 1024 chars)".to_string());
    }
    validate_command(command).map_err(|error| error.to_string())?;
    Ok(Some(command.to_string()))
}

pub(super) fn clean_string_list(values: Option<&[String]>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut cleaned = Vec::new();
    for value in values.into_iter().flatten() {
        let value = value.trim();
        if !value.is_empty() && seen.insert(value.to_string()) {
            cleaned.push(value.to_string());
        }
    }
    cleaned
}

pub(super) fn clean_target_tools(values: Option<&[String]>) -> Vec<String> {
    clean_string_list(values)
        .into_iter()
        .map(|tool| tool.to_ascii_lowercase())
        .collect()
}

pub(super) fn normalize_target_runtime(
    value: Option<String>,
) -> std::result::Result<Option<String>, String> {
    let Some(runtime) = trim_optional_string(value).map(|value| value.to_ascii_lowercase()) else {
        return Ok(None);
    };
    if runtime == "all" {
        return Ok(None);
    }
    if matches!(runtime.as_str(), "local" | "wsl" | "ssh") {
        Ok(Some(runtime))
    } else {
        Err(format!(
            "Unknown targetRuntime '{}'; expected local, wsl, ssh, or all",
            runtime
        ))
    }
}

pub(super) fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.iter().any(|existing| existing == &value) {
        values.push(value);
    }
}

pub(super) fn build_runtime_mcp_policy(
    params: Option<&McpRuntimeMcpPolicyParams>,
    shared_server_names: &[String],
    warnings: &mut Vec<String>,
) -> std::result::Result<LaunchProfileMcpPolicy, String> {
    let mut policy = LaunchProfileMcpPolicy::default();

    if let Some(params) = params {
        policy.mode = parse_runtime_mcp_mode(params.mode.as_deref())?;
        policy.enabled_server_ids = clean_string_list(params.enabled_server_ids.as_deref());
        policy.disabled_server_ids = clean_string_list(params.disabled_server_ids.as_deref());
        if let Some(value) = params.include_ccpanes_mcp {
            policy.include_ccpanes_mcp = value;
        }
        if let Some(value) = params.include_shared_mcp {
            policy.include_shared_mcp = value;
        }
    }

    if !shared_server_names.is_empty() {
        if policy.mode == LaunchProfileMcpMode::Disabled {
            warnings.push(
                "sharedMcpServers were configured, but mcpPolicy.mode is disabled".to_string(),
            );
        } else {
            if policy.mode == LaunchProfileMcpMode::Default {
                policy.mode = LaunchProfileMcpMode::Custom;
            }
            policy.include_shared_mcp = true;
            for name in shared_server_names {
                push_unique(&mut policy.enabled_server_ids, name.clone());
            }
        }
    }

    Ok(policy)
}

pub(super) fn build_runtime_skill_policy(
    params: Option<&McpRuntimeSkillPolicyParams>,
) -> std::result::Result<LaunchProfileSkillPolicy, String> {
    let mut policy = LaunchProfileSkillPolicy::default();

    if let Some(params) = params {
        policy.mode = parse_runtime_skill_mode(params.mode.as_deref())?;
        policy.enabled_skill_ids = clean_string_list(params.enabled_skill_ids.as_deref());
        policy.disabled_skill_ids = clean_string_list(params.disabled_skill_ids.as_deref());
        if let Some(value) = params.include_project_skills {
            policy.include_project_skills = value;
        }
        if let Some(value) = params.include_external_claude_skills {
            policy.include_external_claude_skills = value;
        }
        if let Some(value) = params.include_external_codex_skills {
            policy.include_external_codex_skills = value;
        }
        if let Some(value) = params.include_external_plugin_skills {
            policy.include_external_plugin_skills = value;
        }
        if let Some(target) = trim_optional_string(params.target.clone()) {
            policy.target = target;
        }
    }

    Ok(policy)
}

pub(super) fn validate_runtime_shared_port(
    name: &str,
    port: u16,
    config: &SharedMcpConfig,
    claimed_ports: &HashMap<u16, String>,
) -> std::result::Result<(), String> {
    for (existing_name, server) in &config.servers {
        if existing_name != name && server.port == port {
            return Err(format!(
                "Port {} is already used by shared MCP server '{}'",
                port, existing_name
            ));
        }
    }
    if let Some(owner) = claimed_ports.get(&port) {
        if owner != name {
            return Err(format!(
                "Port {} is already claimed by shared MCP server '{}'",
                port, owner
            ));
        }
    }
    Ok(())
}

pub(super) fn allocate_runtime_shared_port(
    config: &SharedMcpConfig,
    claimed_ports: &HashMap<u16, String>,
) -> std::result::Result<u16, String> {
    for port in config.port_range_start..=config.port_range_end {
        let used_by_config = config.servers.values().any(|server| server.port == port);
        if !used_by_config && !claimed_ports.contains_key(&port) {
            return Ok(port);
        }
    }
    Err(format!(
        "No free shared MCP port in {}..={}",
        config.port_range_start, config.port_range_end
    ))
}

pub(super) fn build_runtime_shared_mcp_servers(
    params: &[McpRuntimeSharedMcpServerParams],
    config: &SharedMcpConfig,
) -> std::result::Result<Vec<(String, SharedMcpServerConfig)>, String> {
    let mut seen_names = HashSet::new();
    let mut claimed_ports: HashMap<u16, String> = HashMap::new();
    let mut servers = Vec::new();

    for param in params {
        let name = required_trimmed(&param.name, "sharedMcpServers[].name")?;
        if !seen_names.insert(name.clone()) {
            return Err(format!(
                "sharedMcpServers contains duplicate server name '{}'",
                name
            ));
        }

        let command = required_trimmed(&param.command, "sharedMcpServers[].command")?;
        let port = if let Some(port) = param.port {
            validate_runtime_shared_port(&name, port, config, &claimed_ports)?;
            port
        } else if let Some(existing) = config.servers.get(&name) {
            validate_runtime_shared_port(&name, existing.port, config, &claimed_ports)?;
            existing.port
        } else {
            allocate_runtime_shared_port(config, &claimed_ports)?
        };

        let bridge_mode = parse_bridge_mode(param.bridge_mode.as_deref())?;
        let server = SharedMcpServerConfig {
            command,
            args: param.args.clone().unwrap_or_default(),
            env: param.env.clone().unwrap_or_default(),
            shared: param.shared.unwrap_or(true),
            port,
            bridge_mode,
            remote: None,
        };
        claimed_ports.insert(port, name.clone());
        servers.push((name, server));
    }

    Ok(servers)
}

pub(super) fn runtime_profile_matches_key(
    profile: &LaunchProfile,
    name: &str,
    alias: Option<&str>,
) -> bool {
    let alias = alias.unwrap_or(name);
    profile.name == name
        || profile.name == alias
        || profile.alias.as_deref() == Some(name)
        || profile.alias.as_deref() == Some(alias)
}

pub(super) fn find_runtime_project_index(
    workspace: &Workspace,
    project_id: Option<&str>,
    project_path: Option<&str>,
) -> std::result::Result<Option<usize>, String> {
    let project_id = project_id.map(str::trim).filter(|value| !value.is_empty());
    let project_path = project_path
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if project_id.is_none() && project_path.is_none() {
        return Ok(None);
    }

    let by_id = project_id.and_then(|id| {
        workspace
            .projects
            .iter()
            .position(|project| project.id == id)
    });
    if let Some(id) = project_id {
        if by_id.is_none() {
            return Err(format!(
                "Project id '{}' was not found in workspace '{}'",
                id, workspace.name
            ));
        }
    }

    let by_path = project_path.and_then(|path| {
        let normalized_path = normalize_path(path);
        workspace
            .projects
            .iter()
            .position(|project| normalize_path(&project.path) == normalized_path)
    });
    if let Some(path) = project_path {
        if by_path.is_none() {
            return Err(format!(
                "Project path '{}' was not found in workspace '{}'",
                path, workspace.name
            ));
        }
    }

    if let (Some(left), Some(right)) = (by_id, by_path) {
        if left != right {
            return Err("projectId and projectPath point to different projects".to_string());
        }
    }

    Ok(by_id.or(by_path))
}

pub(super) fn ensure_mcp_yolo_profile_allowed(
    yolo_mode: bool,
    allow_mcp_yolo_profiles: bool,
) -> std::result::Result<(), String> {
    if !yolo_mode || allow_mcp_yolo_profiles {
        return Ok(());
    }

    Err(
        "MCP YOLO launch profile management is disabled. 请在设置 -> Web 访问 -> MCP 编排服务中开启“允许 agent 管理 YOLO 启动配置”（orchestrator.allowMcpYoloProfiles）后重试；YOLO 会向 CLI 注入 --dangerously-skip-permissions。"
            .to_string(),
    )
}

pub(super) fn resolve_orchestrator_launch_profile(
    service: &LaunchProfileService,
    profile_id: Option<&str>,
    cli_tool: &str,
    runtime_kind: &str,
    yolo_override: Option<bool>,
    allow_mcp_yolo_profiles: bool,
) -> std::result::Result<Option<String>, String> {
    let profile_id = profile_id.map(str::trim).filter(|id| !id.is_empty());
    if let Some(id) = profile_id {
        if service.get_profile(id).is_none() {
            return Err(format!("Launch profile '{}' was not found", id));
        }
    }
    let resolved =
        service.resolve_launch_profile(profile_id, None, None, Some(cli_tool), Some(runtime_kind));
    if let Some(id) = profile_id {
        // 运行配置不区分运行位置（runtime 不参与挑选），落空只可能是 CLI 不匹配。
        if resolved.as_ref().map(|profile| profile.id.as_str()) != Some(id) {
            return Err(format!(
                "Launch profile '{}' does not support CLI '{}'",
                id, cli_tool
            ));
        }
    }
    let yolo = yolo_override.unwrap_or_else(|| resolved.as_ref().is_some_and(|p| p.yolo_mode));
    ensure_mcp_yolo_profile_allowed(yolo, allow_mcp_yolo_profiles)?;
    Ok(resolved.map(|profile| profile.id))
}

pub(super) fn list_launch_profiles_impl(
    launch_profile_service: &LaunchProfileService,
) -> Vec<McpLaunchProfileSummary> {
    launch_profile_service
        .list_profiles()
        .into_iter()
        .map(|profile| McpLaunchProfileSummary {
            id: profile.id,
            name: profile.name,
            cli_tool: profile.target_tools.into_iter().next(),
            runtime: profile.target_runtime,
            yolo: profile.yolo_mode,
            is_default: profile.is_default,
        })
        .collect()
}

pub(super) fn launch_profile_bindings(profile_id: &str, workspaces: &[Workspace]) -> Vec<String> {
    let mut bindings = Vec::new();
    for workspace in workspaces {
        if workspace.launch_profile_id.as_deref() == Some(profile_id) {
            bindings.push(format!("workspace '{}'", workspace.name));
        }
        for project in &workspace.projects {
            if project.launch_profile_id.as_deref() == Some(profile_id) {
                bindings.push(format!(
                    "project '{}' in workspace '{}'",
                    project.alias.as_deref().unwrap_or(&project.id),
                    workspace.name
                ));
            }
        }
    }
    bindings
}

pub(super) fn delete_launch_profile_impl(
    launch_profile_service: &LaunchProfileService,
    workspace_service: &WorkspaceService,
    profile_id: &str,
) -> std::result::Result<(), String> {
    let profile_id = required_trimmed(profile_id, "profileId")?;
    if launch_profile_service.get_profile(&profile_id).is_none() {
        return Err(format!("Launch profile '{}' was not found", profile_id));
    }

    let workspaces = workspace_service
        .list_workspaces()
        .map_err(|error| format!("Failed to list workspace bindings: {}", error))?;
    let bindings = launch_profile_bindings(&profile_id, &workspaces);
    if !bindings.is_empty() {
        return Err(format!(
            "Launch profile '{}' cannot be deleted because it is bound to: {}. 请先在设置 -> Provider -> 启动配置中解除这些绑定；工作空间绑定也可调用 bind_workspace_launch_profile(profileId=null) 解绑。",
            profile_id,
            bindings.join(", ")
        ));
    }

    launch_profile_service
        .delete_profile(&profile_id)
        .map_err(|error| {
            format!(
                "Failed to delete launch profile '{}': {}",
                profile_id, error
            )
        })
}

pub(super) fn bind_workspace_launch_profile_impl(
    launch_profile_service: &LaunchProfileService,
    workspace_service: &WorkspaceService,
    allow_mcp_yolo_profiles: bool,
    params: McpBindWorkspaceLaunchProfileParams,
) -> std::result::Result<McpBindWorkspaceLaunchProfileResult, String> {
    let workspace_name = required_trimmed(&params.workspace_name, "workspaceName")?;
    let profile_id = trim_optional_string(params.profile_id);
    if let Some(profile_id) = profile_id.as_deref() {
        let profile = launch_profile_service
            .get_profile(profile_id)
            .ok_or_else(|| format!("Launch profile '{}' was not found", profile_id))?;
        ensure_mcp_yolo_profile_allowed(profile.yolo_mode, allow_mcp_yolo_profiles)?;
    }

    workspace_service
        .update_workspace_with(&workspace_name, |workspace| {
            workspace.launch_profile_id = profile_id.clone();
            Ok(())
        })
        .map_err(|error| {
            format!(
                "Failed to update launch profile binding for workspace '{}': {}",
                workspace_name, error
            )
        })?;

    Ok(McpBindWorkspaceLaunchProfileResult {
        workspace_name,
        bound: profile_id.is_some(),
        profile_id,
    })
}

impl McpToolHandler {
    pub(super) fn create_runtime_config_impl(
        &self,
        params: McpCreateRuntimeConfigParams,
    ) -> std::result::Result<McpRuntimeConfigResult, String> {
        let dry_run = params.dry_run.unwrap_or(false);
        let mut warnings = Vec::new();
        let yolo_mode = params.yolo_mode.unwrap_or(false);
        ensure_mcp_yolo_profile_allowed(
            yolo_mode,
            self.state
                .settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
        )?;

        let name = required_trimmed(&params.name, "name")?;
        let alias = trim_optional_string(params.alias.clone());
        let provider_id = trim_optional_string(params.provider_id.clone());
        if let Some(provider_id) = provider_id.as_deref() {
            if self
                .state
                .provider_service
                .get_provider(provider_id)
                .is_none()
            {
                return Err(format!("Provider '{}' was not found", provider_id));
            }
        }

        let shared_config = self.state.shared_mcp_service.get_config();
        let shared_servers = build_runtime_shared_mcp_servers(
            params.shared_mcp_servers.as_deref().unwrap_or_default(),
            &shared_config,
        )?;
        let shared_server_names = shared_servers
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();

        let mcp_policy = build_runtime_mcp_policy(
            params.mcp_policy.as_ref(),
            &shared_server_names,
            &mut warnings,
        )?;
        let skill_policy = build_runtime_skill_policy(params.skill_policy.as_ref())?;
        let draft = LaunchProfileDraft {
            name: Some(name.clone()),
            alias: alias.clone(),
            description: trim_optional_string(params.description.clone()),
            provider_id: provider_id.clone(),
            provider_account_id: None,
            model_id: trim_optional_string(params.model_id.clone()),
            adapter_options: HashMap::new(),
            target_tools: clean_target_tools(params.target_tools.as_deref()),
            target_runtime: normalize_target_runtime(params.target_runtime.clone())?,
            yolo_mode,
            mcp_policy,
            skill_policy,
            native_overrides: Default::default(),
            is_default: params.set_default.unwrap_or(false),
        };

        let profiles = self.state.launch_profile_service.list_profiles();
        let requested_profile_id = trim_optional_string(params.profile_id.clone());
        let overwrite_existing = params.overwrite_existing.unwrap_or(false);
        let target_profile_id = if let Some(profile_id) = requested_profile_id {
            if profiles.iter().all(|profile| profile.id != profile_id) {
                return Err(format!("Launch profile '{}' was not found", profile_id));
            }
            Some(profile_id)
        } else if overwrite_existing {
            profiles
                .iter()
                .find(|profile| runtime_profile_matches_key(profile, &name, alias.as_deref()))
                .map(|profile| profile.id.clone())
        } else {
            None
        };

        if let Some(conflict) = profiles.iter().find(|profile| {
            runtime_profile_matches_key(profile, &name, alias.as_deref())
                && target_profile_id.as_deref() != Some(profile.id.as_str())
        }) {
            return Err(format!(
                "Launch profile '{}' already exists as '{}'; pass profileId or overwriteExisting=true",
                name, conflict.id
            ));
        }

        let bind_workspace = params.bind_to_workspace.unwrap_or(false);
        let bind_project = params.bind_to_project.unwrap_or(false);
        let workspace_for_binding = if bind_workspace || bind_project {
            let workspace_name =
                trim_optional_string(params.workspace_name.clone()).ok_or_else(|| {
                    "workspaceName is required when binding a runtime config".to_string()
                })?;
            Some(
                self.state
                    .workspace_service
                    .get_workspace(&workspace_name)
                    .map_err(|error| {
                        format!("Failed to load workspace '{}': {}", workspace_name, error)
                    })?,
            )
        } else {
            None
        };

        let project_index = if bind_project {
            let workspace = workspace_for_binding
                .as_ref()
                .expect("workspace exists when bindProject is true");
            let index = find_runtime_project_index(
                workspace,
                params.project_id.as_deref(),
                params.project_path.as_deref(),
            )?
            .ok_or_else(|| {
                "projectId or projectPath is required when bindToProject=true".to_string()
            })?;
            Some(index)
        } else {
            None
        };
        let bound_workspace = bind_workspace
            .then(|| {
                workspace_for_binding
                    .as_ref()
                    .map(|workspace| workspace.name.clone())
            })
            .flatten();
        let bound_project = project_index.and_then(|index| {
            workspace_for_binding
                .as_ref()
                .map(|workspace| workspace.projects[index].id.clone())
        });

        if dry_run {
            warnings
                .push("dryRun=true; no files were changed and no MCP server was started".into());
            return Ok(McpRuntimeConfigResult {
                profile: None,
                planned_draft: Some(draft),
                resolution: None,
                created_profile: false,
                updated_profile: false,
                planned_mcp_servers: shared_server_names,
                upserted_mcp_servers: Vec::new(),
                started_mcp_servers: Vec::new(),
                bound_workspace,
                bound_project,
                warnings,
                dry_run,
            });
        }

        let mut upserted_mcp_servers = Vec::new();
        for (name, server) in &shared_servers {
            self.state
                .shared_mcp_service
                .upsert_server(name, server.clone())
                .map_err(|error| {
                    format!("Failed to upsert shared MCP server '{}': {}", name, error)
                })?;
            upserted_mcp_servers.push(name.clone());
        }

        let mut started_mcp_servers = Vec::new();
        if params.start_shared_mcp_servers.unwrap_or(false) {
            for name in &upserted_mcp_servers {
                match self.state.shared_mcp_service.start_server(name) {
                    Ok(()) => started_mcp_servers.push(name.clone()),
                    Err(error) if error.contains("already running") => {
                        warnings.push(format!("Shared MCP server '{}' is already running", name));
                    }
                    Err(error) => warnings.push(format!(
                        "Failed to start shared MCP server '{}': {}",
                        name, error
                    )),
                }
            }
        }

        let (profile, created_profile, updated_profile) =
            if let Some(profile_id) = target_profile_id {
                let profile = self
                    .state
                    .launch_profile_service
                    .update_profile(&profile_id, draft.clone())
                    .map_err(|error| {
                        format!(
                            "Failed to update launch profile '{}': {}",
                            profile_id, error
                        )
                    })?;
                (profile, false, true)
            } else {
                let profile = self
                    .state
                    .launch_profile_service
                    .create_profile(draft.clone())
                    .map_err(|error| format!("Failed to create launch profile: {}", error))?;
                (profile, true, false)
            };

        if let Some(workspace) = workspace_for_binding.as_ref() {
            let project_id = project_index.map(|index| workspace.projects[index].id.clone());
            self.state
                .workspace_service
                .update_workspace_with(&workspace.name, |current| {
                    if bind_workspace {
                        current.launch_profile_id = Some(profile.id.clone());
                    }
                    if let Some(project_id) = project_id.as_ref() {
                        let project = current
                            .projects
                            .iter_mut()
                            .find(|p| &p.id == project_id)
                            .ok_or_else(|| format!("Project '{project_id}' no longer exists"))?;
                        project.launch_profile_id = Some(profile.id.clone());
                    }
                    Ok(())
                })
                .map_err(|error| {
                    format!(
                        "Failed to bind launch profile to workspace '{}': {}",
                        workspace.name, error
                    )
                })?;
        }

        let resolution = self.resolve_runtime_profile_preview(
            &profile,
            params.workspace_name.as_deref(),
            bound_project.as_deref().or(params.project_id.as_deref()),
            provider_id.as_deref(),
        )?;

        Ok(McpRuntimeConfigResult {
            profile: Some(profile),
            planned_draft: None,
            resolution: Some(resolution),
            created_profile,
            updated_profile,
            planned_mcp_servers: shared_server_names,
            upserted_mcp_servers,
            started_mcp_servers,
            bound_workspace,
            bound_project,
            warnings,
            dry_run,
        })
    }

    pub(super) fn resolve_runtime_profile_preview(
        &self,
        profile: &LaunchProfile,
        workspace_name: Option<&str>,
        project_id: Option<&str>,
        provider_id: Option<&str>,
    ) -> Result<LaunchProfileResolution, String> {
        let request = LaunchProfilePreviewRequest {
            profile_id: Some(profile.id.clone()),
            use_system_default: false,
            workspace_name: workspace_name.map(str::to_string),
            project_id: project_id.map(str::to_string),
            provider_id: provider_id.map(str::to_string),
            provider_account_id: None,
            model_id: None,
            provider_selection: LaunchProviderSelection::Inherit,
            cli_tool: profile.target_tools.first().cloned(),
            runtime_kind: profile.target_runtime.clone(),
        };
        let default_provider_id = self
            .state
            .provider_service
            .get_default_provider_id(request.cli_tool.as_deref().unwrap_or("claude"));

        self.state
            .launch_profile_service
            .resolve_profile_with_provider(
                &request,
                &self
                    .state
                    .workspace_service
                    .list_workspaces()
                    .map_err(|error| error.to_string())?,
                &self.state.provider_service.list_providers(),
                default_provider_id.as_deref(),
                &self.state.shared_mcp_service.get_config(),
                &self.state.shared_mcp_service.get_running_servers_urls(),
                self.state.local_terminal_service.cli_registry(),
            )
            .map_err(|error| error.to_string())
    }

    pub(super) fn supported_cli_launcher_ids(&self) -> Vec<String> {
        self.state
            .local_terminal_service
            .cli_registry()
            .list_tools()
            .into_iter()
            .map(|info| info.id.clone())
            .collect()
    }

    pub(super) fn list_cli_launcher_overrides_impl(&self) -> serde_json::Value {
        let supported_tools = self
            .state
            .local_terminal_service
            .cli_registry()
            .list_tools()
            .into_iter()
            .map(|info| {
                serde_json::json!({
                    "id": info.id,
                    "displayName": info.display_name,
                    "defaultCommand": info.executable,
                    "versionArgs": info.version_args,
                })
            })
            .collect::<Vec<_>>();
        let settings = self.state.settings_service.get_settings();
        serde_json::json!({
            "supportedTools": supported_tools,
            "overrides": settings.cli_launchers.overrides,
            "effectiveOn": "new local sessions"
        })
    }

    pub(super) fn set_cli_launcher_override_impl(
        &self,
        params: McpSetCliLauncherOverrideParams,
    ) -> std::result::Result<serde_json::Value, String> {
        let supported_ids = self.supported_cli_launcher_ids();
        let cli_tool_id = normalize_cli_launcher_tool_id(&params.cli_tool_id, &supported_ids)?;
        let command = normalize_cli_launcher_override_command(&params.command)?;
        let mut settings = self.state.settings_service.get_settings();
        let cleared = match command {
            Some(command) => {
                settings
                    .cli_launchers
                    .overrides
                    .insert(cli_tool_id.clone(), CliLauncherOverride { command });
                false
            }
            None => {
                settings.cli_launchers.overrides.remove(&cli_tool_id);
                true
            }
        };
        settings.merge_missing_defaults();
        let saved_command = settings
            .cli_launchers
            .command_for(&cli_tool_id)
            .map(str::to_string);
        self.state
            .settings_service
            .update_settings(settings)
            .map_err(|error| error.to_string())?;

        Ok(serde_json::json!({
            "cliToolId": cli_tool_id,
            "command": saved_command,
            "cleared": cleared,
            "effectiveOn": "new local sessions"
        }))
    }

    pub(super) fn clear_cli_launcher_override_impl(
        &self,
        params: McpCliLauncherToolParams,
    ) -> std::result::Result<serde_json::Value, String> {
        self.set_cli_launcher_override_impl(McpSetCliLauncherOverrideParams {
            cli_tool_id: params.cli_tool_id,
            command: String::new(),
        })
    }
}

// ============ CLI Launcher MCP 参数 ============

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpCliLauncherToolParams {
    /// CLI 工具 ID，例如 claude、codex、gemini、kimi、opencode、cursor。
    #[serde(alias = "cli_tool_id", alias = "cliTool")]
    pub(super) cli_tool_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpSetCliLauncherOverrideParams {
    /// CLI 工具 ID，例如 claude、codex、gemini、kimi、opencode、cursor。
    #[serde(alias = "cli_tool_id", alias = "cliTool")]
    pub(super) cli_tool_id: String,
    /// 要用于新本地会话的可执行程序路径或命令名，例如 reclaude 或 C:\...\reclaude.exe。
    pub(super) command: String,
}

// ============ Runtime Config MCP 参数 ============

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpRuntimeMcpPolicyParams {
    /// MCP 模式：default / custom / disabled
    pub(super) mode: Option<String>,
    /// custom 模式下启用的 MCP server ID/name
    pub(super) enabled_server_ids: Option<Vec<String>>,
    /// default/custom 模式下禁用的 MCP server ID/name
    pub(super) disabled_server_ids: Option<Vec<String>>,
    /// 是否注入 CC-Panes 自身 orchestrator MCP
    pub(super) include_ccpanes_mcp: Option<bool>,
    /// 是否注入共享 MCP server
    pub(super) include_shared_mcp: Option<bool>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpRuntimeSkillPolicyParams {
    /// Skill 模式：core / custom / disabled
    pub(super) mode: Option<String>,
    /// custom 模式下启用的 Skill ID
    pub(super) enabled_skill_ids: Option<Vec<String>>,
    /// core/custom 模式下禁用的 Skill ID
    pub(super) disabled_skill_ids: Option<Vec<String>>,
    /// 是否启用工作空间项目 Skill
    pub(super) include_project_skills: Option<bool>,
    /// 是否允许 Claude 全局 Agent Skills
    pub(super) include_external_claude_skills: Option<bool>,
    /// 是否允许 Codex 全局 Skills
    pub(super) include_external_codex_skills: Option<bool>,
    /// 是否允许 Claude plugin 注入的 Skills
    pub(super) include_external_plugin_skills: Option<bool>,
    /// Skill 注入目标，当前主要使用 session
    pub(super) target: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpRuntimeSharedMcpServerParams {
    /// 共享 MCP server 名称，也是运行配置中引用的 server ID
    pub(super) name: String,
    /// 原始启动命令，如 npx
    pub(super) command: String,
    /// 命令参数，如 ["-y", "@upstash/context7-mcp"]
    pub(super) args: Option<Vec<String>>,
    /// 环境变量
    pub(super) env: Option<HashMap<String, String>>,
    /// 是否作为共享 MCP 启用，默认 true
    pub(super) shared: Option<bool>,
    /// 指定端口；不传则复用同名 server 端口或从共享 MCP 端口池分配
    pub(super) port: Option<u16>,
    /// 桥接模式：mcp-proxy / native-http
    pub(super) bridge_mode: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpCreateRuntimeConfigParams {
    /// 可选：指定已有运行配置 ID 时更新该配置
    pub(super) profile_id: Option<String>,
    /// 运行配置名称
    pub(super) name: String,
    /// 可选别名；不传时后端会默认使用 name
    pub(super) alias: Option<String>,
    /// 描述
    pub(super) description: Option<String>,
    /// 绑定 Provider ID
    pub(super) provider_id: Option<String>,
    /// 从该 Provider 选择的模型 ID；不传时使用 Provider 默认模型
    pub(super) model_id: Option<String>,
    /// 适用 CLI 工具，如 ["claude"] 或 ["codex"]；不传表示全部
    pub(super) target_tools: Option<Vec<String>>,
    /// 适用运行时：local / wsl / ssh；不传表示全部
    pub(super) target_runtime: Option<String>,
    /// 是否启用 YOLO（会向 CLI 注入危险的跳过权限参数）。仅当用户在设置中显式开启
    /// orchestrator.allowMcpYoloProfiles 时允许。
    pub(super) yolo_mode: Option<bool>,
    /// MCP 策略
    pub(super) mcp_policy: Option<McpRuntimeMcpPolicyParams>,
    /// Skill 策略
    pub(super) skill_policy: Option<McpRuntimeSkillPolicyParams>,
    /// 可选：同时创建/更新共享 MCP server
    pub(super) shared_mcp_servers: Option<Vec<McpRuntimeSharedMcpServerParams>>,
    /// 是否立即启动 sharedMcpServers 中声明的 server，默认 false
    pub(super) start_shared_mcp_servers: Option<bool>,
    /// 可选：绑定目标工作空间
    pub(super) workspace_name: Option<String>,
    /// 可选：绑定目标项目 ID
    pub(super) project_id: Option<String>,
    /// 可选：绑定目标项目路径
    pub(super) project_path: Option<String>,
    /// 是否将该运行配置设为工作空间默认配置，默认 false
    pub(super) bind_to_workspace: Option<bool>,
    /// 是否将该运行配置设为项目配置，默认 false
    pub(super) bind_to_project: Option<bool>,
    /// 是否设为系统默认运行配置，默认 false
    pub(super) set_default: Option<bool>,
    /// name/alias 已存在时是否更新已有配置，默认 false
    pub(super) overwrite_existing: Option<bool>,
    /// 只返回计划，不写入配置文件或启动进程
    pub(super) dry_run: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpRuntimeConfigResult {
    pub(super) profile: Option<LaunchProfile>,
    pub(super) planned_draft: Option<LaunchProfileDraft>,
    pub(super) resolution: Option<LaunchProfileResolution>,
    pub(super) created_profile: bool,
    pub(super) updated_profile: bool,
    pub(super) planned_mcp_servers: Vec<String>,
    pub(super) upserted_mcp_servers: Vec<String>,
    pub(super) started_mcp_servers: Vec<String>,
    pub(super) bound_workspace: Option<String>,
    pub(super) bound_project: Option<String>,
    pub(super) warnings: Vec<String>,
    pub(super) dry_run: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpLaunchProfileIdParams {
    /// 要删除的启动配置 ID
    profile_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpBindWorkspaceLaunchProfileParams {
    /// 目标工作空间名称
    pub(super) workspace_name: String,
    /// 要绑定的启动配置 ID；传 null 表示解绑
    pub(super) profile_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpLaunchProfileSummary {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) cli_tool: Option<String>,
    pub(super) runtime: Option<String>,
    pub(super) yolo: bool,
    pub(super) is_default: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct McpBindWorkspaceLaunchProfileResult {
    pub(super) workspace_name: String,
    pub(super) profile_id: Option<String>,
    pub(super) bound: bool,
}

#[tool_router(router = launch_profile_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 列出全部启动配置的 id、名称、CLI、运行时、YOLO 标记和默认标记。
    #[tool]
    async fn list_launch_profiles(&self) -> String {
        debug!("mcp::list_launch_profiles");
        serde_json::to_string_pretty(&list_launch_profiles_impl(
            &self.state.launch_profile_service,
        ))
        .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error))
    }

    /// 创建或更新运行配置。可同时创建共享 MCP server，并可绑定到 workspace/project。
    /// yoloMode=true 会注入 --dangerously-skip-permissions，仅当用户显式开启
    /// orchestrator.allowMcpYoloProfiles 时允许。
    #[tool]
    async fn create_runtime_config(
        &self,
        Parameters(params): Parameters<McpCreateRuntimeConfigParams>,
    ) -> String {
        info!(name = %params.name, dry_run = params.dry_run.unwrap_or(false), "mcp::create_runtime_config");
        match self.create_runtime_config_impl(params) {
            Ok(result) => serde_json::to_string_pretty(&result)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 删除指定启动配置。配置仍被工作空间或项目绑定时拒绝删除并列出全部绑定方。
    #[tool]
    async fn delete_launch_profile(
        &self,
        Parameters(params): Parameters<McpLaunchProfileIdParams>,
    ) -> String {
        info!(profile_id = %params.profile_id, "mcp::delete_launch_profile");
        match delete_launch_profile_impl(
            &self.state.launch_profile_service,
            &self.state.workspace_service,
            &params.profile_id,
        ) {
            Ok(()) => serde_json::json!({
                "profileId": params.profile_id,
                "deleted": true,
            })
            .to_string(),
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 将启动配置绑定到工作空间；profileId 传 null 表示解绑。绑定 YOLO profile 前必须在
    /// 设置中开启 orchestrator.allowMcpYoloProfiles。
    #[tool]
    async fn bind_workspace_launch_profile(
        &self,
        Parameters(params): Parameters<McpBindWorkspaceLaunchProfileParams>,
    ) -> String {
        info!(workspace = %params.workspace_name, profile_id = ?params.profile_id, "mcp::bind_workspace_launch_profile");
        match bind_workspace_launch_profile_impl(
            &self.state.launch_profile_service,
            &self.state.workspace_service,
            self.state
                .settings_service
                .get_settings()
                .orchestrator
                .allow_mcp_yolo_profiles,
            params,
        ) {
            Ok(result) => serde_json::to_string_pretty(&result)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 列出 AI 可管理的 CLI 启动命令覆盖配置。覆盖只影响新建的本地会话。
    #[tool]
    async fn list_cli_launcher_overrides(&self) -> String {
        debug!("mcp::list_cli_launcher_overrides");
        serde_json::to_string_pretty(&self.list_cli_launcher_overrides_impl())
            .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error))
    }

    /// 设置某个 CLI 工具的新本地会话启动命令覆盖。传空字符串会清除覆盖。
    #[tool]
    async fn set_cli_launcher_override(
        &self,
        Parameters(params): Parameters<McpSetCliLauncherOverrideParams>,
    ) -> String {
        info!(cli_tool_id = %params.cli_tool_id, "mcp::set_cli_launcher_override");
        match self.set_cli_launcher_override_impl(params) {
            Ok(result) => serde_json::to_string_pretty(&result)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: {}", error),
        }
    }

    /// 清除某个 CLI 工具的新本地会话启动命令覆盖，恢复使用默认命令。
    #[tool]
    async fn clear_cli_launcher_override(
        &self,
        Parameters(params): Parameters<McpCliLauncherToolParams>,
    ) -> String {
        info!(cli_tool_id = %params.cli_tool_id, "mcp::clear_cli_launcher_override");
        match self.clear_cli_launcher_override_impl(params) {
            Ok(result) => serde_json::to_string_pretty(&result)
                .unwrap_or_else(|error| format!("错误: 序列化失败: {}", error)),
            Err(error) => format!("错误: {}", error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_cli_launcher_tool_id_accepts_registered_tools() {
        let supported = vec![
            "claude".to_string(),
            "codex".to_string(),
            "gemini".to_string(),
        ];

        assert_eq!(
            normalize_cli_launcher_tool_id(" Claude ", &supported).unwrap(),
            "claude"
        );
        assert_eq!(
            normalize_cli_launcher_tool_id("codex", &supported).unwrap(),
            "codex"
        );
    }

    #[test]
    fn test_normalize_cli_launcher_tool_id_rejects_none_and_unknown() {
        let supported = vec!["claude".to_string()];

        assert!(normalize_cli_launcher_tool_id("none", &supported)
            .unwrap_err()
            .contains("does not have a launcher"));
        assert!(normalize_cli_launcher_tool_id("reclaude", &supported)
            .unwrap_err()
            .contains("Unknown cliToolId"));
    }

    #[test]
    fn test_normalize_cli_launcher_override_command_trims_quotes_and_clears_blank() {
        assert_eq!(
            normalize_cli_launcher_override_command(r#" "C:\Program Files\reclaude.exe" "#)
                .unwrap()
                .as_deref(),
            Some(r"C:\Program Files\reclaude.exe")
        );
        assert_eq!(
            normalize_cli_launcher_override_command("   ").unwrap(),
            None
        );
    }

    #[test]
    fn test_normalize_cli_launcher_override_command_rejects_shell_operators() {
        assert!(normalize_cli_launcher_override_command("claude; rm -rf /").is_err());
        assert!(normalize_cli_launcher_override_command("claude\n--version").is_err());
    }

    #[test]
    fn test_parse_runtime_config_modes() {
        assert_eq!(
            parse_runtime_mcp_mode(Some("custom")).unwrap(),
            LaunchProfileMcpMode::Custom
        );
        assert_eq!(
            parse_runtime_skill_mode(Some("disabled")).unwrap(),
            LaunchProfileSkillMode::Disabled
        );
        assert_eq!(
            parse_bridge_mode(Some("nativeHttp")).unwrap(),
            BridgeMode::NativeHttp
        );
        assert!(parse_runtime_mcp_mode(Some("unknown")).is_err());
    }

    #[test]
    fn launch_profile_mcp_yolo_gate_requires_explicit_permission() {
        assert!(ensure_mcp_yolo_profile_allowed(false, false).is_ok());
        assert!(ensure_mcp_yolo_profile_allowed(true, true).is_ok());

        let error = ensure_mcp_yolo_profile_allowed(true, false).unwrap_err();
        assert!(error.contains("allowMcpYoloProfiles"));
        assert!(error.contains("设置"));
    }

    #[test]
    fn launch_profile_mcp_list_bind_unbind_and_delete_guard_round_trip() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let profile_service = LaunchProfileService::new(dir.path().join("launch-profiles.json"));
        let workspace_service = WorkspaceService::new(dir.path().join("workspaces"));
        workspace_service
            .create_workspace("workspace-a", Some("/tmp/workspace-a"))
            .expect("create workspace");

        let profile = profile_service
            .create_profile(LaunchProfileDraft {
                name: Some("Claude YOLO".into()),
                alias: None,
                description: None,
                provider_id: None,
                provider_account_id: None,
                model_id: None,
                adapter_options: HashMap::new(),
                target_tools: vec!["claude".into()],
                target_runtime: Some("local".into()),
                yolo_mode: true,
                mcp_policy: Default::default(),
                skill_policy: Default::default(),
                native_overrides: Default::default(),
                is_default: false,
            })
            .expect("create profile");

        let listed = list_launch_profiles_impl(&profile_service);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, profile.id);
        assert_eq!(listed[0].cli_tool.as_deref(), Some("claude"));
        // 运行配置不区分运行位置：传入的 targetRuntime 被忽略，一份配置多处通用
        assert_eq!(listed[0].runtime, None);
        assert!(listed[0].yolo);
        assert!(listed[0].is_default);

        bind_workspace_launch_profile_impl(
            &profile_service,
            &workspace_service,
            true,
            McpBindWorkspaceLaunchProfileParams {
                workspace_name: "workspace-a".into(),
                profile_id: Some(profile.id.clone()),
            },
        )
        .expect("bind profile");
        assert_eq!(
            workspace_service
                .get_workspace("workspace-a")
                .expect("load bound workspace")
                .launch_profile_id
                .as_deref(),
            Some(profile.id.as_str())
        );

        let gate_error = bind_workspace_launch_profile_impl(
            &profile_service,
            &workspace_service,
            false,
            McpBindWorkspaceLaunchProfileParams {
                workspace_name: "workspace-a".into(),
                profile_id: Some(profile.id.clone()),
            },
        )
        .unwrap_err();
        assert!(gate_error.contains("allowMcpYoloProfiles"));

        let error = delete_launch_profile_impl(&profile_service, &workspace_service, &profile.id)
            .unwrap_err();
        assert!(error.contains("workspace-a"));
        assert!(error.contains("解绑"));

        bind_workspace_launch_profile_impl(
            &profile_service,
            &workspace_service,
            false,
            McpBindWorkspaceLaunchProfileParams {
                workspace_name: "workspace-a".into(),
                profile_id: None,
            },
        )
        .expect("unbind profile");
        assert!(workspace_service
            .get_workspace("workspace-a")
            .expect("load unbound workspace")
            .launch_profile_id
            .is_none());

        delete_launch_profile_impl(&profile_service, &workspace_service, &profile.id)
            .expect("delete unbound profile");
        assert!(profile_service.get_profile(&profile.id).is_none());
    }

    #[test]
    fn test_build_runtime_shared_mcp_servers_allocates_and_reuses_ports() {
        let mut config = SharedMcpConfig::default();
        config.servers.insert(
            "context7".into(),
            SharedMcpServerConfig {
                command: "npx".into(),
                args: vec!["-y".into(), "@upstash/context7-mcp".into()],
                env: HashMap::new(),
                shared: true,
                port: 3100,
                bridge_mode: BridgeMode::McpProxy,
                remote: None,
            },
        );
        let params = vec![
            McpRuntimeSharedMcpServerParams {
                name: "context7".into(),
                command: "npx".into(),
                args: Some(vec!["-y".into(), "@upstash/context7-mcp".into()]),
                env: None,
                shared: None,
                port: None,
                bridge_mode: None,
            },
            McpRuntimeSharedMcpServerParams {
                name: "playwright".into(),
                command: "npx".into(),
                args: Some(vec!["-y".into(), "@playwright/mcp".into()]),
                env: None,
                shared: None,
                port: None,
                bridge_mode: None,
            },
        ];

        let servers = build_runtime_shared_mcp_servers(&params, &config).unwrap();

        assert_eq!(servers[0].0, "context7");
        assert_eq!(servers[0].1.port, 3100);
        assert_eq!(servers[1].0, "playwright");
        assert_eq!(servers[1].1.port, 3101);
    }
}
