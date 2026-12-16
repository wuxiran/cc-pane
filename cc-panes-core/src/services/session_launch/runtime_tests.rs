use super::*;
use crate::models::WorkspaceCliEnvironmentDefaults;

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
    let info =
        resolve_wsl_launch_info(r"D:\workspace\repo", Some(&workspace)).expect("resolve wsl info");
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
