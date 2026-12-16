//! 启动预览：一次启动最终会用哪个配置、供应商、MCP 与技能。

use super::skills::core_skill_ids;
use super::LaunchProfileService;
use crate::models::launch_profile::{
    LaunchProfile, LaunchProfilePreviewRequest, LaunchProfileResolution, ResolvedMcpServer,
    SharedMcpUrls, SkillCompatibility,
};
use crate::models::provider::Provider;
use crate::models::shared_mcp::SharedMcpConfig;
use crate::models::Workspace;
use crate::services::{
    adapt_plan_for_runtime, resolve_provider_plan, validate_provider_runtime,
    ProviderResolutionInput, ResolvedProviderPlan,
};
use crate::utils::error::AppError;
use crate::utils::{AppResult, LaunchRuntime};
use cc_cli_adapters::CliToolRegistry;
use std::collections::HashMap;

impl LaunchProfileService {
    pub fn resolve_profile(
        &self,
        request: &LaunchProfilePreviewRequest,
        workspaces: &[Workspace],
        _providers: &[Provider],
        shared_mcp: &SharedMcpConfig,
        running_mcp_urls: &SharedMcpUrls,
    ) -> LaunchProfileResolution {
        let workspace = request
            .workspace_name
            .as_deref()
            .and_then(|name| workspaces.iter().find(|ws| ws.name == name));
        let profile_id = if request.use_system_default {
            None
        } else {
            Self::previewed_profile_id(request, workspace)
        };
        let cli_tool = request.cli_tool.as_deref();
        let runtime_kind = request.runtime_kind.as_deref();
        let profile = if request.use_system_default {
            None
        } else {
            self.resolve_launch_profile(
                request.profile_id.as_deref(),
                workspace,
                request.project_id.as_deref(),
                cli_tool,
                runtime_kind,
            )
        };

        let mut warnings = Vec::new();
        if let Some(id) = profile_id {
            self.push_compatibility_warnings(
                id,
                profile.as_ref(),
                cli_tool,
                runtime_kind,
                &mut warnings,
            );
        }

        let mcp_servers = match profile.as_ref() {
            Some(profile) => Self::resolve_mcp(profile, shared_mcp, running_mcp_urls),
            None => Self::default_mcp(shared_mcp, running_mcp_urls),
        };
        let skills = match (profile.as_ref(), workspace) {
            (Some(profile), Some(workspace)) => {
                self.resolve_skills(profile, workspace, &mut warnings)
            }
            (Some(profile), None) => self.resolve_base_skills(profile, &mut warnings),
            (None, Some(workspace)) => Self::default_skills(workspace),
            (None, None) => core_skill_ids(),
        };

        LaunchProfileResolution {
            profile_id: profile.as_ref().map(|profile| profile.id.clone()),
            profile_name: if request.use_system_default {
                Some("System Default".to_string())
            } else {
                profile.as_ref().map(|profile| profile.name.clone())
            },
            profile_alias: if request.use_system_default {
                Some("系统默认配置".to_string())
            } else {
                profile.as_ref().map(|profile| {
                    profile
                        .alias
                        .clone()
                        .unwrap_or_else(|| profile.name.clone())
                })
            },
            // Provider precedence and validation are projected by the command through the
            // shared provider resolver used by create_session.
            provider_id: None,
            provider_account_id: None,
            provider_name: None,
            provider_account_name: None,
            model_id: None,
            model_label: None,
            model_source: None,
            mcp_servers,
            skills,
            skill_compatibility: None,
            degraded: !warnings.is_empty(),
            warnings,
        }
    }

    /// 预览针对的配置：显式指定 → 项目绑定 → 工作空间绑定。
    fn previewed_profile_id<'a>(
        request: &'a LaunchProfilePreviewRequest,
        workspace: Option<&'a Workspace>,
    ) -> Option<&'a str> {
        request
            .profile_id
            .as_deref()
            .or_else(|| {
                request.project_id.as_deref().and_then(|project_id| {
                    workspace.and_then(|ws| {
                        ws.projects
                            .iter()
                            .find(|project| project.id == project_id)
                            .and_then(|project| project.launch_profile_id.as_deref())
                    })
                })
            })
            .or_else(|| workspace.and_then(|ws| ws.launch_profile_id.as_deref()))
    }

    /// 指定的配置没被选中、不兼容或不存在时给出提示。
    fn push_compatibility_warnings(
        &self,
        id: &str,
        profile: Option<&LaunchProfile>,
        cli_tool: Option<&str>,
        runtime_kind: Option<&str>,
        warnings: &mut Vec<String>,
    ) {
        match self.selected_profile_compatibility(id, cli_tool, runtime_kind) {
            Some(true) if profile.map(|p| p.id.as_str()) != Some(id) => {
                warnings.push(format!("Launch profile '{}' was not selected", id));
            }
            Some(false) => warnings.push(format!(
                "Launch profile '{}' is not compatible with {} in {}",
                id,
                cli_tool.unwrap_or("current CLI"),
                runtime_kind.unwrap_or("current runtime")
            )),
            None => warnings.push(format!("Launch profile '{}' was not found", id)),
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_profile_with_provider(
        &self,
        request: &LaunchProfilePreviewRequest,
        workspaces: &[Workspace],
        providers: &[Provider],
        default_provider_id: Option<&str>,
        shared_mcp: &SharedMcpConfig,
        running_mcp_urls: &SharedMcpUrls,
        registry: &CliToolRegistry,
    ) -> AppResult<LaunchProfileResolution> {
        let mut resolution =
            self.resolve_profile(request, workspaces, providers, shared_mcp, running_mcp_urls);
        let workspace = request
            .workspace_name
            .as_deref()
            .and_then(|name| workspaces.iter().find(|workspace| workspace.name == name));
        let profile = resolution
            .profile_id
            .as_deref()
            .and_then(|id| self.get_profile(id));
        let cli_tool = preview_cli_tool(request.cli_tool.as_deref())?;
        let mut provider_plan = resolve_provider_plan(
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
                    .and_then(|workspace| workspace.provider_id.as_deref()),
                requested_account_id: request.provider_account_id.as_deref(),
                profile_account_id: profile
                    .as_ref()
                    .and_then(|profile| profile.provider_account_id.as_deref()),
                workspace_account_id: workspace
                    .and_then(|workspace| workspace.provider_account_id.as_deref()),
                default_provider_id,
                adapter_options: profile.as_ref().map(|profile| &profile.adapter_options),
            },
            providers,
            registry,
        )?;
        if let Some(runtime) = preview_runtime(request.runtime_kind.as_deref())? {
            let account_requested = request
                .provider_account_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty());
            if let Some(note) =
                adapt_plan_for_runtime(&mut provider_plan, runtime, cli_tool, account_requested)
            {
                resolution.warnings.push(note);
            }
            validate_provider_runtime(&provider_plan, runtime, cli_tool)?;
        }
        apply_provider_plan(&mut resolution, &provider_plan, cli_tool);
        resolution.skill_compatibility = resolve_skill_compatibility(
            cli_tool,
            profile.as_ref(),
            &resolution.mcp_servers,
            registry,
        );
        Ok(resolution)
    }
}

/// 把供应商解析结果写进预览。
fn apply_provider_plan(
    resolution: &mut LaunchProfileResolution,
    provider_plan: &ResolvedProviderPlan,
    cli_tool: crate::models::CliTool,
) {
    resolution.provider_id = provider_plan
        .provider
        .as_ref()
        .map(|provider| provider.id.clone());
    resolution.provider_name = provider_plan
        .provider
        .as_ref()
        .map(|provider| provider.name.clone());
    resolution.provider_account_id = provider_plan.account_id.clone();
    resolution.provider_account_name = provider_plan.provider.as_ref().and_then(|provider| {
        provider
            .resolve_account(provider_plan.account_id.as_deref(), cli_tool.as_id())
            .map(|account| account.name.clone())
    });
    resolution.model_id = provider_plan.model_id.clone();
    resolution.model_label = provider_plan.model_label.clone();
    resolution.model_source = Some(provider_plan.model_source.as_str().to_string());
}

pub(super) fn preview_cli_tool(value: Option<&str>) -> AppResult<crate::models::CliTool> {
    use crate::models::CliTool;

    let raw = value.unwrap_or("none").trim();
    let normalized = raw.to_ascii_lowercase();
    let cli_tool = CliTool::from_id(&normalized).ok_or_else(|| {
        AppError::coded_with_params(
            "PROVIDER_UNSUPPORTED",
            format!("Unknown CLI tool '{raw}'"),
            HashMap::from([("cliTool".to_string(), raw.to_string())]),
        )
    })?;
    Ok(cli_tool)
}

fn preview_runtime(value: Option<&str>) -> AppResult<Option<LaunchRuntime>> {
    let runtime = match value {
        None => None,
        Some("local") => Some(LaunchRuntime::Local),
        Some("wsl") => Some(LaunchRuntime::Wsl),
        Some("ssh") => Some(LaunchRuntime::Ssh),
        Some(other) => {
            return Err(AppError::coded_with_params(
                "PROVIDER_UNSUPPORTED",
                format!("Unknown launch runtime '{other}'"),
                HashMap::from([("runtimeKind".to_string(), other.to_string())]),
            ));
        }
    };
    Ok(runtime)
}

fn resolve_skill_compatibility(
    requested_cli_tool: crate::models::CliTool,
    profile: Option<&LaunchProfile>,
    mcp_servers: &[ResolvedMcpServer],
    registry: &CliToolRegistry,
) -> Option<SkillCompatibility> {
    let cli_tool = match requested_cli_tool {
        crate::models::CliTool::None => profile.and_then(|profile| {
            (profile.target_tools.len() == 1).then(|| profile.target_tools[0].clone())
        }),
        _ => Some(requested_cli_tool.as_id().to_string()),
    }?;

    let Some(adapter) = registry.get(&cli_tool) else {
        return Some(SkillCompatibility {
            cli_tool,
            reason: Some("cliNotRegistered".to_string()),
            ..Default::default()
        });
    };

    let delivery_modes = adapter.skill_delivery_modes();
    // 能否送达读注入描述（docs/110 批 0）：投递模式非空不等于真的有人消费——jcode 声明了
    // NativeSkill，但没人写 `~/.jcode/skills`，此前 UI 据此误报「可用」。
    let can_use_portable_skills = adapter.injection_profile().skills.deliverable();
    let ccpanes_mcp_enabled = mcp_servers
        .iter()
        .any(|server| server.id == "ccpanes" && server.enabled);
    let can_control_orchestration = adapter.capabilities().supports_mcp && ccpanes_mcp_enabled;
    let reason = if !can_use_portable_skills {
        Some("noSkillDelivery".to_string())
    } else if !adapter.capabilities().supports_mcp {
        Some("mcpUnsupported".to_string())
    } else if !ccpanes_mcp_enabled {
        Some("ccpanesMcpDisabled".to_string())
    } else {
        None
    };

    Some(SkillCompatibility {
        cli_tool,
        delivery_modes,
        can_use_portable_skills,
        can_control_orchestration,
        can_report_result: adapter.can_report_task_result() && ccpanes_mcp_enabled,
        reason,
    })
}
