use super::*;

fn context(root: &std::path::Path) -> TerminalLinkContext {
    TerminalLinkContext {
        project_path: root.to_string_lossy().to_string(),
        runtime_kind: "local".to_string(),
    }
}

#[test]
fn terminal_path_link_commands_fail_closed_without_context() {
    let error = resolve_authorized_context(None, "src/main.rs").expect_err("missing context");
    assert_eq!(error.code(), Some("TERMINAL_PATH_CONTEXT_UNAVAILABLE"));
}

#[test]
fn terminal_path_link_commands_reject_default_open_for_directories() {
    let error = validate_desktop_action(
        TerminalPathKind::Directory,
        TerminalPathDesktopAction::OpenDefault,
    )
    .expect_err("directory default action");
    assert_eq!(error.code(), Some("TERMINAL_PATH_ACTION_UNSUPPORTED"));
    assert!(validate_desktop_action(
        TerminalPathKind::Directory,
        TerminalPathDesktopAction::Reveal,
    )
    .is_ok());
}

#[test]
fn terminal_path_link_commands_resolve_explicit_external_directories() {
    let parent = tempfile::tempdir().expect("parent");
    let root = parent.path().join("project");
    let outside_dir = parent.path().join("outside-dir");
    std::fs::create_dir_all(&root).expect("project root");
    std::fs::create_dir_all(&outside_dir).expect("outside directory");

    let resolved = resolve_authorized_context(Some(context(&root)), &outside_dir.to_string_lossy())
        .expect("desktop command should resolve the directory for confirmation");

    assert_eq!(resolved.kind, TerminalPathKind::Directory);
    // 越界必须显式带信号——前端确认框据此出差异化警示
    assert!(resolved.outside_project_root);
}

#[test]
fn terminal_path_link_commands_resolve_explicit_external_files() {
    // agent 回报里常给出项目外的产物路径（如 ~/Desktop/dist/xx.zip）：显式绝对路径的文件同样放行确认
    let parent = tempfile::tempdir().expect("parent");
    let root = parent.path().join("project");
    let outside_file = parent.path().join("dist").join("installer.zip");
    std::fs::create_dir_all(&root).expect("project root");
    std::fs::create_dir_all(outside_file.parent().unwrap()).expect("dist");
    std::fs::write(&outside_file, "zip").expect("outside file");

    let resolved =
        resolve_authorized_context(Some(context(&root)), &outside_file.to_string_lossy())
            .expect("explicit absolute file outside the project resolves for confirmation");
    assert_eq!(resolved.kind, TerminalPathKind::File);
    assert!(resolved.outside_project_root);

    // 相对路径仍不许借 `..` 越出项目根
    let escaped = resolve_authorized_context(Some(context(&root)), "../dist/installer.zip")
        .expect_err("relative escape stays rejected");
    assert_eq!(escaped.code(), Some("TERMINAL_PATH_OUTSIDE_ROOT"));
}

#[test]
fn terminal_path_link_commands_expand_home_for_local_sessions_only() {
    let Some(home) = dirs::home_dir() else { return };
    let marker = tempfile::Builder::new()
        .prefix(".ccpanes-path-link-")
        .tempfile_in(&home)
        .expect("marker file in home");
    let name = marker
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let root = tempfile::tempdir().expect("project root");

    let resolved = resolve_authorized_context(Some(context(root.path())), &format!("~/{name}"))
        .expect("~/ resolves against the home directory");
    assert_eq!(resolved.kind, TerminalPathKind::File);
    assert!(resolved.outside_project_root);

    // WSL 的 `~` 是发行版里的家目录，宿主机不展开
    let mut wsl = context(root.path());
    wsl.runtime_kind = "wsl".to_string();
    assert!(resolve_authorized_context(Some(wsl), &format!("~/{name}")).is_err());
}

#[test]
fn terminal_path_link_commands_mark_inside_paths_as_not_outside() {
    let root = tempfile::tempdir().expect("project root");
    let inside = root.path().join("src");
    std::fs::create_dir_all(&inside).expect("inside directory");

    let resolved = resolve_authorized_context(Some(context(root.path())), "src")
        .expect("inside directory resolves");

    assert_eq!(resolved.kind, TerminalPathKind::Directory);
    assert!(!resolved.outside_project_root);
}

#[test]
fn terminal_path_link_action_reauthorizes_after_target_changes() {
    let root = tempfile::tempdir().expect("project root");
    let target = root.path().join("target.txt");
    std::fs::write(&target, "before").expect("target file");
    let trusted = context(root.path());

    resolve_authorized_action_context(
        Some(trusted.clone()),
        "target.txt",
        TerminalPathDesktopAction::OpenDefault,
    )
    .expect("initial action authorization");
    std::fs::remove_file(&target).expect("remove target");
    let deleted = resolve_authorized_action_context(
        Some(trusted.clone()),
        "target.txt",
        TerminalPathDesktopAction::OpenDefault,
    )
    .expect_err("deleted target must fail closed");
    assert_eq!(deleted.code(), Some("TERMINAL_PATH_UNAVAILABLE"));

    std::fs::create_dir(&target).expect("replace file with directory");
    let changed_kind = resolve_authorized_action_context(
        Some(trusted),
        "target.txt",
        TerminalPathDesktopAction::OpenDefault,
    )
    .expect_err("changed target kind must be revalidated");
    assert_eq!(
        changed_kind.code(),
        Some("TERMINAL_PATH_ACTION_UNSUPPORTED")
    );
}

#[test]
fn terminal_path_link_action_fails_when_session_closed() {
    let error =
        resolve_authorized_action_context(None, "src/main.rs", TerminalPathDesktopAction::Reveal)
            .expect_err("closed session must fail closed");
    assert_eq!(error.code(), Some("TERMINAL_PATH_CONTEXT_UNAVAILABLE"));
}

#[test]
fn terminal_path_link_action_maps_opener_failures_without_paths() {
    let error = map_desktop_action_result::<&str>(Err("C:\\private\\secret.txt"))
        .expect_err("opener failure");
    assert_eq!(error.code(), Some("TERMINAL_PATH_ACTION_FAILED"));
    assert!(!error.message().contains("private"));
}
