//! 启动 runtime 解析：runtime kind（local / WSL / SSH）选择、项目启动上下文、
//! WSL UNC / Windows 路径换算、SSH 连接信息与 fork 运行时校验。
use super::*;
#[cfg(target_os = "windows")]
use cc_panes_core::utils::canonical_project_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchRuntimeKind {
    Local,
    Wsl,
    Ssh,
}

impl LaunchRuntimeKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Wsl => "wsl",
            Self::Ssh => "ssh",
        }
    }
}

pub(super) fn parse_launch_runtime_kind(
    value: &str,
) -> std::result::Result<LaunchRuntimeKind, String> {
    match value {
        "local" => Ok(LaunchRuntimeKind::Local),
        "wsl" => Ok(LaunchRuntimeKind::Wsl),
        "ssh" => Ok(LaunchRuntimeKind::Ssh),
        other => Err(format!(
            "Unknown runtimeKind '{}'; expected local, wsl, or ssh",
            other
        )),
    }
}

pub(super) fn workspace_environment_to_runtime_kind(
    environment: WorkspaceLaunchEnvironment,
) -> LaunchRuntimeKind {
    match environment {
        WorkspaceLaunchEnvironment::Local => LaunchRuntimeKind::Local,
        WorkspaceLaunchEnvironment::Wsl => LaunchRuntimeKind::Wsl,
        WorkspaceLaunchEnvironment::Ssh => LaunchRuntimeKind::Ssh,
    }
}

pub(super) fn workspace_runtime_kind(workspace: &Workspace) -> LaunchRuntimeKind {
    workspace_environment_to_runtime_kind(workspace.default_environment)
}

pub(super) fn cli_workspace_default(
    workspace: &Workspace,
    cli_tool: &str,
) -> Option<LaunchRuntimeKind> {
    workspace
        .cli_environment_defaults
        .as_ref()?
        .get(cli_tool)
        .map(workspace_environment_to_runtime_kind)
}

pub(super) fn effective_cli_default_key(cli_tool: Option<&str>) -> &str {
    cli_tool.unwrap_or("claude")
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedLaunchRuntime {
    pub(super) kind: LaunchRuntimeKind,
    pub(super) source: &'static str,
    pub(super) notice: Option<String>,
    pub(super) wsl: Option<WslLaunchInfo>,
    pub(super) ssh: Option<SshConnectionInfo>,
}

pub(super) fn resolve_runtime_launch_cwd(
    project_path: &str,
    requested_cwd: Option<&str>,
    runtime: &ResolvedLaunchRuntime,
) -> std::result::Result<String, String> {
    let default_cwd = runtime
        .ssh
        .as_ref()
        .map(|ssh| ssh.remote_path.as_str())
        .or_else(|| runtime.wsl.as_ref().map(|wsl| wsl.remote_path.as_str()))
        .unwrap_or(project_path);
    let cwd = requested_cwd.unwrap_or(default_cwd).trim();
    if runtime.kind == LaunchRuntimeKind::Ssh {
        if cwd.chars().any(char::is_control)
            || !(cwd.starts_with('/') || cwd == "~" || cwd.starts_with("~/"))
        {
            return Err(
                "SSH cwd must be an absolute remote directory or home-relative path".into(),
            );
        }
        return Ok(cwd.to_string());
    }
    resolve_dispatch_cwd(default_cwd, requested_cwd)
}

#[cfg_attr(not(any(test, target_os = "windows")), allow(dead_code))]
pub(super) fn parse_wsl_unc_path(path: &str) -> Option<(String, String)> {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim();
    let rest = trimmed.strip_prefix("//")?;
    let mut parts = rest.split('/').filter(|part| !part.is_empty());
    let host = parts.next()?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }

    let distro = parts.next()?.trim();
    if distro.is_empty() {
        return None;
    }

    let suffix = parts.collect::<Vec<_>>().join("/");
    let remote_path = if suffix.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", suffix)
    };

    Some((distro.to_string(), remote_path))
}

#[cfg(target_os = "windows")]
pub(super) fn windows_path_to_wsl_path(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    let normalized = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    let bytes = normalized.as_bytes();
    if normalized.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }

    let suffix = normalized[2..].trim_start_matches('/');
    if suffix.is_empty() {
        return Some(format!("/mnt/{}", (bytes[0] as char).to_ascii_lowercase()));
    }

    Some(format!(
        "/mnt/{}/{}",
        (bytes[0] as char).to_ascii_lowercase(),
        suffix
    ))
}

pub(super) fn find_workspace_for_launch(
    project_path: &str,
    workspace_name: Option<&str>,
    workspace_service: &WorkspaceService,
) -> Option<Workspace> {
    let normalized_project_path = normalize_path(project_path);
    workspace_name
        .and_then(|name| workspace_service.get_workspace(name).ok())
        .or_else(|| {
            workspace_service
                .list_workspaces()
                .ok()
                .and_then(|workspaces| {
                    workspaces.into_iter().find(|workspace| {
                        workspace
                            .projects
                            .iter()
                            .any(|project| normalize_path(&project.path) == normalized_project_path)
                    })
                })
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProjectLaunchContext {
    pub(super) workspace_name: Option<String>,
    pub(super) workspace_path: Option<String>,
    pub(super) launch_profile_id: Option<String>,
}

pub(super) fn resolve_project_launch_context(
    project_path: &str,
    workspace_name: Option<&str>,
    explicit_profile_id: Option<&str>,
    workspace_service: &WorkspaceService,
) -> ProjectLaunchContext {
    let workspace = find_workspace_for_launch(project_path, workspace_name, workspace_service);
    let normalized_project_path = normalize_path(project_path);
    let project_profile_id = workspace.as_ref().and_then(|workspace| {
        workspace
            .projects
            .iter()
            .find(|project| normalize_path(&project.path) == normalized_project_path)
            .and_then(|project| trim_optional_string(project.launch_profile_id.clone()))
    });

    let workspace_profile_id = workspace
        .as_ref()
        .and_then(|workspace| trim_optional_string(workspace.launch_profile_id.clone()));

    ProjectLaunchContext {
        workspace_name: workspace.as_ref().map(|workspace| workspace.name.clone()),
        workspace_path: workspace.and_then(|workspace| workspace.path),
        launch_profile_id: trim_optional_string(explicit_profile_id.map(str::to_string))
            .or(project_profile_id)
            .or(workspace_profile_id),
    }
}

pub(super) fn apply_project_launch_context_to_request(
    request: &mut CoreCreateSessionRequest,
    context: &ProjectLaunchContext,
) {
    request.workspace_name = context.workspace_name.clone();
    request.workspace_path = request
        .workspace_path
        .clone()
        .or_else(|| context.workspace_path.clone());
    request.launch_profile_id = context.launch_profile_id.clone();
}

#[cfg(target_os = "windows")]
pub(super) fn join_remote_path(root: &str, relative: &str) -> String {
    let root = root.trim_end_matches('/');
    let relative = relative.trim_start_matches('/');
    if relative.is_empty() {
        root.to_string()
    } else {
        format!("{root}/{relative}")
    }
}

#[cfg(target_os = "windows")]
pub(super) fn workspace_relative_path(project_path: &str, workspace_path: &str) -> Option<String> {
    let display_project = canonical_project_path(project_path).replace('\\', "/");
    let display_workspace = canonical_project_path(workspace_path).replace('\\', "/");
    let identity_project = project_identity_key(project_path).replace('\\', "/");
    let identity_workspace = project_identity_key(workspace_path).replace('\\', "/");
    if identity_project == identity_workspace {
        return Some(String::new());
    }
    let identity_prefix = format!("{}/", identity_workspace.trim_end_matches('/'));
    if !identity_project.starts_with(&identity_prefix) {
        return None;
    }
    let display_prefix_len = display_workspace.trim_end_matches('/').len() + 1;
    display_project
        .get(display_prefix_len..)
        .map(str::to_string)
}

#[cfg(target_os = "windows")]
pub(super) fn resolve_wsl_launch_info(
    project_path: &str,
    workspace: Option<&Workspace>,
) -> Option<WslLaunchInfo> {
    if let Some((distro, remote_path)) = parse_wsl_unc_path(project_path) {
        return Some(WslLaunchInfo {
            remote_path,
            workspace_remote_path: workspace
                .and_then(|ws| ws.wsl.as_ref())
                .and_then(|cfg| cfg.remote_path.clone())
                .filter(|path| !path.trim().is_empty()),
            distro: Some(distro),
        });
    }

    let normalized_project_path = normalize_path(project_path);
    let workspace_remote_path = workspace
        .and_then(|ws| ws.wsl.as_ref())
        .and_then(|cfg| cfg.remote_path.clone())
        .filter(|path| !path.trim().is_empty());
    let remote_path = workspace
        .and_then(|ws| {
            ws.projects
                .iter()
                .find(|project| normalize_path(&project.path) == normalized_project_path)
                .and_then(|project| project.wsl_remote_path.clone())
                .filter(|path| !path.trim().is_empty())
                .or_else(|| {
                    let workspace_path = ws.path.as_deref()?;
                    let relative = workspace_relative_path(project_path, workspace_path)?;
                    let remote_root = workspace_remote_path.as_deref()?;
                    Some(join_remote_path(remote_root, &relative))
                })
        })
        .or_else(|| windows_path_to_wsl_path(project_path))?;

    Some(WslLaunchInfo {
        remote_path,
        workspace_remote_path,
        distro: workspace
            .and_then(|ws| ws.wsl.as_ref())
            .and_then(|cfg| cfg.distro.clone())
            .filter(|distro| !distro.trim().is_empty()),
    })
}

#[cfg(not(target_os = "windows"))]
pub(super) fn resolve_wsl_launch_info(
    _project_path: &str,
    _workspace: Option<&Workspace>,
) -> Option<WslLaunchInfo> {
    None
}

pub(super) fn resolve_ssh_launch_info(
    project_path: &str,
    workspace: Option<&Workspace>,
    ssh_machine_service: &SshMachineService,
) -> Option<SshConnectionInfo> {
    let normalized_project_path = normalize_path(project_path);
    if let Some(project_ssh) = workspace.and_then(|ws| {
        ws.projects
            .iter()
            .find(|project| normalize_path(&project.path) == normalized_project_path)
            .and_then(|project| project.ssh.clone())
    }) {
        return Some(project_ssh);
    }

    let ssh_launch = workspace.and_then(|ws| ws.ssh_launch.as_ref())?;
    let machine_id = ssh_launch.machine_id.as_deref()?.trim();
    let remote_path = ssh_launch.remote_path.as_deref()?.trim();
    if machine_id.is_empty() || remote_path.is_empty() {
        return None;
    }
    let machine = ssh_machine_service.get(machine_id)?;
    Some(SshConnectionInfo {
        host: machine.host,
        port: machine.port,
        user: machine.user,
        remote_path: remote_path.to_string(),
        identity_file: machine.identity_file,
        machine_id: Some(machine.id),
        auth_method: Some(machine.auth_method),
    })
}

pub(super) fn runtime_notice(
    workspace: Option<&Workspace>,
    kind: LaunchRuntimeKind,
    source: &'static str,
    cli_tool: Option<&str>,
) -> Option<String> {
    let workspace = workspace?;
    let default = workspace_runtime_kind(workspace);
    let cli_tool = cli_tool.unwrap_or("claude");
    if source == "explicit" && default != kind {
        return Some(format!(
            "workspace '{}' 默认是 {}，本次按显式 runtimeKind='{}' 启动。",
            workspace.name,
            default.as_str(),
            kind.as_str()
        ));
    }
    if source == "history" && default != kind {
        return Some(format!(
            "workspace '{}' 默认是 {}，resume 历史记录为 {}，本次按历史 runtimeKind 启动。",
            workspace.name,
            default.as_str(),
            kind.as_str()
        ));
    }
    if source == "path" && kind == LaunchRuntimeKind::Wsl {
        return Some(format!(
            "workspace '{}' 项目路径是 WSL UNC，已按 WSL 启动；如需 Windows local 请传 runtimeKind='local'。",
            workspace.name
        ));
    }
    if source == "cli_workspace_default" && kind == LaunchRuntimeKind::Wsl {
        return Some(format!(
            "workspace '{}' 中 {} 默认是 WSL，未传 runtimeKind，已按 WSL 启动；如需 Windows local 请传 runtimeKind='local'。",
            workspace.name,
            cli_tool
        ));
    }
    if source == "workspace_default" && kind == LaunchRuntimeKind::Wsl {
        return Some(format!(
            "workspace '{}' 默认是 WSL，未传 runtimeKind，已按 WSL 启动；如需 Windows local，请传 runtimeKind='local'。",
            workspace.name
        ));
    }
    None
}

pub(super) fn select_launch_runtime_kind(
    explicit_runtime: Option<LaunchRuntimeKind>,
    history_runtime: Option<LaunchRuntimeKind>,
    cli_default: Option<LaunchRuntimeKind>,
    path_runtime: Option<LaunchRuntimeKind>,
    workspace_default: Option<LaunchRuntimeKind>,
) -> (LaunchRuntimeKind, &'static str) {
    // 优先级：explicit > history > path/UNC > cli_workspace_default > workspace_default。
    // path（WSL UNC 推断）必须高于 per-CLI 默认，避免 WSL UNC 项目被 CLI 默认 local
    // 错误覆盖；只有显式 runtimeKind 能压过 UNC 推断。
    if let Some(runtime) = explicit_runtime {
        (runtime, "explicit")
    } else if let Some(runtime) = history_runtime {
        (runtime, "history")
    } else if let Some(runtime) = path_runtime {
        (runtime, "path")
    } else if let Some(runtime) = cli_default {
        (runtime, "cli_workspace_default")
    } else if let Some(runtime) = workspace_default {
        (runtime, "workspace_default")
    } else {
        (LaunchRuntimeKind::Local, "default")
    }
}

/// 分叉必须在源会话所在的环境里启动：CLI 是到当前环境的会话库里按 ID 找历史的。
pub(super) fn validate_fork_runtime(
    state: &AppState,
    fork_session_id: &str,
    runtime: &ResolvedLaunchRuntime,
) -> std::result::Result<(), String> {
    let source_runtime = state
        .launch_history_service
        .find_by_resume_session_id(fork_session_id)
        .ok()
        .flatten()
        .and_then(|record| parse_launch_runtime_kind(&record.runtime_kind).ok());
    match fork_runtime_conflict(source_runtime, runtime.kind) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// `source` 是源会话启动记录里的环境（查不到记录时为 None，交给 CLI 自己判断）。
pub(super) fn fork_runtime_conflict(
    source: Option<LaunchRuntimeKind>,
    target: LaunchRuntimeKind,
) -> Option<String> {
    if target == LaunchRuntimeKind::Ssh {
        return Some("暂不支持分叉 SSH 上的会话".to_string());
    }
    match source {
        Some(source) if source != target => Some(format!(
            "源会话在 {} 环境，不能在 {} 环境分叉；去掉 runtimeKind 或改成 {}",
            source.as_str(),
            target.as_str(),
            source.as_str()
        )),
        _ => None,
    }
}

pub(super) fn resolve_launch_runtime(
    project_path: &str,
    workspace_name: Option<&str>,
    cli_tool: Option<&str>,
    requested_runtime: Option<&str>,
    resume_id: Option<&str>,
    state: &AppState,
) -> std::result::Result<ResolvedLaunchRuntime, String> {
    let effective_cli = effective_cli_default_key(cli_tool);
    let workspace =
        find_workspace_for_launch(project_path, workspace_name, &state.workspace_service);
    let explicit_runtime = requested_runtime
        .map(str::trim)
        .filter(|runtime| !runtime.is_empty())
        .map(parse_launch_runtime_kind)
        .transpose()?;
    // 源会话（resume / fork 的来源）的启动记录：没显式指定环境时它决定环境；
    // 指定了 wsl 时它仍然决定发行版——会话库在记录的那个发行版里。
    let history_record = resume_id.and_then(|id| {
        state
            .launch_history_service
            .find_by_resume_session_id(id)
            .ok()
            .flatten()
    });
    let history_record_runtime = history_record
        .as_ref()
        .and_then(|record| parse_launch_runtime_kind(&record.runtime_kind).ok());
    let history_runtime = if explicit_runtime.is_none() {
        history_record_runtime
    } else {
        None
    };
    let path_runtime = if explicit_runtime.is_none() && history_runtime.is_none() {
        #[cfg(target_os = "windows")]
        {
            parse_wsl_unc_path(project_path).map(|_| LaunchRuntimeKind::Wsl)
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    } else {
        None
    };
    let cli_default = if explicit_runtime.is_none() && history_runtime.is_none() {
        workspace
            .as_ref()
            .and_then(|workspace| cli_workspace_default(workspace, effective_cli))
    } else {
        None
    };
    let workspace_default = workspace.as_ref().map(workspace_runtime_kind);

    let (kind, source) = select_launch_runtime_kind(
        explicit_runtime,
        history_runtime,
        cli_default,
        path_runtime,
        workspace_default,
    );

    let wsl = if kind == LaunchRuntimeKind::Wsl {
        let resolved = resolve_wsl_launch_info(project_path, workspace.as_ref());
        if resolved.is_none() {
            return Err(match source {
                "explicit" => {
                    "runtimeKind='wsl' 但无法解析 WSL 路径。请配置 workspace.wsl.remotePath、项目 wslRemotePath，或传可转换的 Windows 路径。".to_string()
                }
                "workspace_default" => workspace
                    .as_ref()
                    .map(|ws| format!(
                        "workspace '{}' 默认是 WSL，但无法解析 WSL 路径。请选择 local，或配置 WSL 路径。",
                        ws.name
                    ))
                    .unwrap_or_else(|| "无法解析 WSL 路径。".to_string()),
                "cli_workspace_default" => workspace
                    .as_ref()
                    .map(|ws| format!(
                        "workspace '{}' 的 {} 默认为 WSL，但缺少 WSL 远端路径配置。请在工作空间设置中为 WSL 配置 remotePath，或修改 {} 的默认环境。",
                        ws.name,
                        effective_cli,
                        effective_cli
                    ))
                    .unwrap_or_else(|| "无法解析 WSL 路径。".to_string()),
                _ => "无法解析 WSL 路径。".to_string(),
            });
        }
        let source_distro = history_record
            .as_ref()
            .filter(|_| history_record_runtime == Some(LaunchRuntimeKind::Wsl))
            .and_then(|record| record.wsl_distro.clone())
            .filter(|distro| !distro.trim().is_empty());
        resolved.map(|mut info| {
            // 同一个盘符项目可能在两个发行版里用过：按工作空间当前配置选发行版，
            // 会到错的会话库里找源会话。
            if let Some(distro) = source_distro {
                info.distro = Some(distro);
            }
            info
        })
    } else {
        None
    };

    let ssh = if kind == LaunchRuntimeKind::Ssh {
        let resolved =
            resolve_ssh_launch_info(project_path, workspace.as_ref(), &state.ssh_machine_service);
        if resolved.is_none() {
            return Err(match source {
                "explicit" => {
                    "runtimeKind='ssh' 但无法解析 SSH 连接。请配置 workspace.sshLaunch 或使用已登记的 SSH 项目。".to_string()
                }
                "workspace_default" => workspace
                    .as_ref()
                    .map(|ws| format!(
                        "workspace '{}' 默认是 SSH，但 SSH 配置不完整。请选择 local/wsl，或补齐 SSH 运行环境。",
                        ws.name
                    ))
                    .unwrap_or_else(|| "无法解析 SSH 连接。".to_string()),
                "cli_workspace_default" => workspace
                    .as_ref()
                    .map(|ws| format!(
                        "workspace '{}' 的 {} 默认为 SSH，但 SSH 配置不完整。请在工作空间设置中补齐 SSH machineId/remotePath，或修改 {} 的默认环境。",
                        ws.name,
                        effective_cli,
                        effective_cli
                    ))
                    .unwrap_or_else(|| "无法解析 SSH 连接。".to_string()),
                _ => "无法解析 SSH 连接。".to_string(),
            });
        }
        resolved
    } else {
        None
    };

    Ok(ResolvedLaunchRuntime {
        kind,
        source,
        notice: runtime_notice(workspace.as_ref(), kind, source, Some(effective_cli)),
        wsl,
        ssh,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::WorkspaceCliEnvironmentDefaults;

    #[test]
    fn test_parse_wsl_unc_path_localhost() {
        assert_eq!(
            parse_wsl_unc_path(r"\\wsl.localhost\Ubuntu\home\dev\repo"),
            Some(("Ubuntu".to_string(), "/home/dev/repo".to_string()))
        );
    }

    #[test]
    fn test_parse_wsl_unc_path_wsl_dollar_root() {
        assert_eq!(
            parse_wsl_unc_path(r"\\wsl$\Debian"),
            Some(("Debian".to_string(), "/".to_string()))
        );
    }

    #[test]
    fn fork_must_launch_where_its_source_session_lives() {
        use LaunchRuntimeKind::{Local, Ssh, Wsl};
        // 查不到源会话记录：不拦，由 CLI 自己报找不到会话。
        assert!(fork_runtime_conflict(None, Local).is_none());
        assert!(fork_runtime_conflict(Some(Local), Local).is_none());
        assert!(fork_runtime_conflict(Some(Wsl), Wsl).is_none());
        // 源在 WSL、却要在宿主机起（或反过来）：会到错的会话库里找。
        assert!(fork_runtime_conflict(Some(Wsl), Local)
            .unwrap()
            .contains("wsl"));
        assert!(fork_runtime_conflict(Some(Local), Wsl).is_some());
        // SSH 不管是显式传的还是推断出来的都拒绝。
        assert!(fork_runtime_conflict(None, Ssh).unwrap().contains("SSH"));
        assert!(fork_runtime_conflict(Some(Ssh), Ssh).is_some());
    }

    #[test]
    fn test_launch_runtime_explicit_local_overrides_workspace_wsl_default() {
        let selected = select_launch_runtime_kind(
            Some(LaunchRuntimeKind::Local),
            None,
            None,
            None,
            Some(LaunchRuntimeKind::Wsl),
        );

        assert_eq!(selected, (LaunchRuntimeKind::Local, "explicit"));
    }

    #[test]
    fn test_launch_runtime_resume_history_overrides_workspace_wsl_default() {
        let selected = select_launch_runtime_kind(
            None,
            Some(LaunchRuntimeKind::Local),
            Some(LaunchRuntimeKind::Wsl),
            Some(LaunchRuntimeKind::Ssh),
            Some(LaunchRuntimeKind::Wsl),
        );

        assert_eq!(selected, (LaunchRuntimeKind::Local, "history"));
    }

    #[test]
    fn test_launch_runtime_path_overrides_cli_default() {
        let selected = select_launch_runtime_kind(
            None,
            None,
            Some(LaunchRuntimeKind::Local),
            Some(LaunchRuntimeKind::Wsl),
            Some(LaunchRuntimeKind::Wsl),
        );

        // path（WSL UNC）优先于 per-CLI 默认；只有显式 runtimeKind 能压过它。
        assert_eq!(selected, (LaunchRuntimeKind::Wsl, "path"));
    }

    #[test]
    fn test_launch_runtime_cli_default_overrides_workspace_default_without_path() {
        let selected = select_launch_runtime_kind(
            None,
            None,
            Some(LaunchRuntimeKind::Local),
            None,
            Some(LaunchRuntimeKind::Wsl),
        );

        // 无 path 推断时，per-CLI 默认仍胜过 workspace 默认。
        assert_eq!(
            selected,
            (LaunchRuntimeKind::Local, "cli_workspace_default")
        );
    }

    #[test]
    fn test_launch_runtime_path_overrides_workspace_default_when_cli_default_missing() {
        let selected = select_launch_runtime_kind(
            None,
            None,
            None,
            Some(LaunchRuntimeKind::Wsl),
            Some(LaunchRuntimeKind::Local),
        );

        assert_eq!(selected, (LaunchRuntimeKind::Wsl, "path"));
    }

    #[test]
    fn test_cli_workspace_default_handles_missing_and_matching_values() {
        let mut workspace = Workspace::new("ws".to_string(), Some("D:/ws".to_string()));
        assert_eq!(cli_workspace_default(&workspace, "codex"), None);

        workspace.cli_environment_defaults = Some(WorkspaceCliEnvironmentDefaults {
            claude: Some(WorkspaceLaunchEnvironment::Local),
            codex: None,
        });

        assert_eq!(cli_workspace_default(&workspace, "gemini"), None);
        assert_eq!(cli_workspace_default(&workspace, "codex"), None);
        assert_eq!(
            cli_workspace_default(&workspace, "claude"),
            Some(LaunchRuntimeKind::Local)
        );
    }

    #[test]
    fn test_effective_cli_default_key_uses_claude_when_missing() {
        assert_eq!(effective_cli_default_key(None), "claude");
        assert_eq!(effective_cli_default_key(Some("codex")), "codex");
    }

    #[test]
    fn test_runtime_notice_for_cli_workspace_default_wsl() {
        let mut workspace = Workspace::new("ws".to_string(), Some("D:/ws".to_string()));
        workspace.cli_environment_defaults = Some(WorkspaceCliEnvironmentDefaults {
            claude: None,
            codex: Some(WorkspaceLaunchEnvironment::Wsl),
        });

        let notice = runtime_notice(
            Some(&workspace),
            LaunchRuntimeKind::Wsl,
            "cli_workspace_default",
            Some("codex"),
        )
        .expect("notice");

        assert!(notice.contains("codex 默认是 WSL"));
    }

    #[test]
    fn test_runtime_notice_for_path_wsl_unc() {
        let workspace = Workspace::new("ws".to_string(), Some("D:/ws".to_string()));

        // M5 后，WSL UNC 路径优先于 CLI 的 local 默认，source 为 "path"。
        let notice = runtime_notice(
            Some(&workspace),
            LaunchRuntimeKind::Wsl,
            "path",
            Some("claude"),
        )
        .expect("notice");

        assert!(notice.contains("项目路径是 WSL UNC"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_resolve_wsl_launch_info_prefers_workspace_project_remote_path() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let service = WorkspaceService::new(dir.path().to_path_buf());

        service
            .create_workspace("ws-wsl", Some(r"D:\workspace"))
            .expect("create workspace");
        service
            .add_project("ws-wsl", r"D:\workspace\repo")
            .expect("add project");

        let mut workspace = service.get_workspace("ws-wsl").expect("load workspace");
        workspace.default_environment = crate::models::WorkspaceLaunchEnvironment::Wsl;
        workspace.wsl = Some(crate::models::WorkspaceWslConfig {
            distro: Some("Ubuntu".to_string()),
            remote_path: Some("/home/dev/workspace".to_string()),
        });
        workspace.projects[0].wsl_remote_path = Some("/home/dev/workspace/repo".to_string());
        service
            .write_workspace_json("ws-wsl", &workspace)
            .expect("persist workspace");

        let workspace = service.get_workspace("ws-wsl").expect("load workspace");
        let info = resolve_wsl_launch_info(r"D:\workspace\repo", Some(&workspace))
            .expect("resolve wsl info");
        assert_eq!(info.remote_path, "/home/dev/workspace/repo");
        assert_eq!(
            info.workspace_remote_path,
            Some("/home/dev/workspace".to_string())
        );
        assert_eq!(info.distro, Some("Ubuntu".to_string()));
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_resolve_wsl_launch_info_is_disabled_on_non_windows() {
        assert!(resolve_wsl_launch_info(r"\\wsl.localhost\Ubuntu\home\dev\repo", None).is_none());
    }
}
