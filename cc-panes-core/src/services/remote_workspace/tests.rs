use super::*;

#[test]
fn the_same_remote_directory_always_maps_to_one_local_directory() {
    let data = tempfile::tempdir().unwrap();
    let dir = |id: &str, name: &str, path: &str| {
        local_dir(data.path(), id, name, &RemoteRoot::new(path).unwrap())
    };
    let first = dir("m", "RTX 5090 (A/B)", r"D:\Work\App");
    assert_eq!(first.file_name().unwrap(), "App@RTX-5090--A-B");
    assert_eq!(first.parent(), dir("m", "x", "d:/work/App/").parent());
    assert_ne!(dir("m", "x", "/srv/app"), dir("m", "x", "/srv/App"));
    assert_ne!(dir("m", "x", "/srv/app"), dir("n", "x", "/srv/app"));
    // 机器改名后仍用原来的目录
    std::fs::create_dir_all(&first).unwrap();
    std::fs::write(first.join(MARKER_FILE), "{}").unwrap();
    assert_eq!(dir("m", "renamed", r"D:\Work\App"), first);
}

#[test]
fn instructions_include_the_remote_project_rules() {
    let root = RemoteRoot::new(r"D:\work").unwrap();
    let text = instructions_text("5090", &root, Some("Use tabs."));
    assert!(text.contains("PowerShell") && text.contains(r"D:\work") && text.contains("Use tabs."));
    assert!(!instructions_text("5090", &root, None).contains("Project instructions"));
}

#[test]
fn a_placeholder_folder_only_opens_with_a_supporting_cli_on_this_computer() {
    let plain = tempfile::tempdir().unwrap();
    assert!(!check_launch(plain.path(), "Codex", false, "wsl").unwrap());

    let remote = tempfile::tempdir().unwrap();
    std::fs::write(
        remote.path().join(MARKER_FILE),
        r#"{"machineId":"m1","machineName":"gpu","path":"/srv/app"}"#,
    )
    .unwrap();
    assert!(check_launch(remote.path(), "Claude Code", true, "local").unwrap());
    for (cli, supported, runtime) in [("Codex", false, "local"), ("Claude Code", true, "wsl")] {
        let error =
            AppError::from(check_launch(remote.path(), cli, supported, runtime).unwrap_err());
        assert_eq!(error.code(), Some("REMOTE_WORKSPACE_LAUNCH_UNSUPPORTED"));
        assert!(error.to_string().contains("gpu") && error.to_string().contains(cli));
    }
}

#[test]
fn a_password_kept_only_in_memory_is_reported_before_connecting() {
    let data = tempfile::tempdir().unwrap();
    let credentials = Arc::new(SshCredentialService::new_memory());
    let connection = Arc::new(SshConnectionService::new(
        credentials.clone(),
        data.path().join("ssh-known-hosts"),
    ));
    // 端口 1 连不上：能拿到这个错误码说明没有走到连接
    let machine: SshMachine = serde_json::from_str(
        r#"{"id":"m1","name":"gpu","host":"127.0.0.1","port":1,"authMethod":"password",
"createdAt":"","updatedAt":""}"#,
    )
    .unwrap();
    credentials.store_temporary_password("m1", "secret");
    let error = prepare(data.path(), connection.clone(), &machine, "/srv/app").unwrap_err();
    let error = AppError::from(error);
    assert_eq!(error.code(), Some("REMOTE_WORKSPACE_PASSWORD_NOT_SAVED"));
    assert!(error.to_string().contains("gpu"));

    // 存进钥匙串之后不再拦，接下来才是连接失败
    credentials.store_password("m1", "secret").unwrap();
    let error = AppError::from(prepare(data.path(), connection, &machine, "/srv/app").unwrap_err());
    assert_eq!(error.code(), None);
}
