//! 启动参数解析：cliTool 准入、providerSelection、启动档（含 MCP YOLO 开关）。
use super::*;

/// 解析 `launch_task` 的 `cliTool` 参数。
///
/// 准入白名单不再硬编码在这里——改查 adapter 自己声明的
/// `supports_orchestrated_launch`（`cc-cli-adapters`）。语义与此前一致：
/// 已验证编排链路的 CLI 放行，已注册但未验证的报「暂不支持」，未注册的报「未知」。
/// `none` 不是可编排的 CLI，与未注册同样拒绝。
pub fn parse_launch_cli_tool(
    registry: &CliToolRegistry,
    cli_tool: Option<&str>,
) -> std::result::Result<CliTool, String> {
    let raw = cli_tool.unwrap_or("claude").trim();
    let normalized = raw.to_ascii_lowercase();
    let parsed = CliTool::from_id(&normalized).filter(|tool| *tool != CliTool::None);
    let Some(tool) = parsed else {
        return Err(format!("Unknown cliTool '{}'", raw));
    };
    let orchestrated = registry
        .get(tool.as_id())
        .map(|adapter| adapter.capabilities().supports_orchestrated_launch)
        .unwrap_or(false);
    if orchestrated {
        Ok(tool)
    } else {
        Err(format!(
            "CLI tool '{}' is not supported by launch_task yet; use direct terminal launch instead",
            raw
        ))
    }
}

/// cliTool、providerSelection、permissionMode 三个纯解析器按统一顺序跑（docs/121 2.8b）：
/// 同时出错时先报 cliTool，再 providerSelection，最后 permissionMode。启动管线与持久化派发
/// （在登记父会话 leader、建绑定之前）共用它。
pub fn validate_launch_choices(
    registry: &CliToolRegistry,
    cli_tool: Option<&str>,
    provider_selection: Option<&str>,
    permission_mode: Option<&str>,
) -> std::result::Result<(CliTool, LaunchProviderSelection, Option<bool>), String> {
    let cli_tool = parse_launch_cli_tool(registry, cli_tool)?;
    let selection = parse_provider_selection(provider_selection)?;
    let yolo = dispatch_permission_yolo_mode(permission_mode)?;
    Ok((cli_tool, selection, yolo))
}

pub fn parse_provider_selection(
    provider_selection: Option<&str>,
) -> std::result::Result<LaunchProviderSelection, String> {
    match provider_selection.unwrap_or("inherit") {
        "inherit" => Ok(LaunchProviderSelection::Inherit),
        "explicit" => Ok(LaunchProviderSelection::Explicit),
        "none" => Ok(LaunchProviderSelection::None),
        other => Err(format!("Unknown providerSelection '{}'", other)),
    }
}

pub fn trim_optional_string(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn ensure_mcp_yolo_profile_allowed(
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

pub fn resolve_orchestrator_launch_profile(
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
