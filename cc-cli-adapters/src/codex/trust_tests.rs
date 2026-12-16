use super::*;
#[cfg(unix)]
use crate::codex::tests::login_account_context;
use tempfile::tempdir;

/// YOLO 信任预写落在账号目录的 config.toml 上；它是指向默认目录的链接时写原件，
/// 链接本身保留（设置继续共享）。
#[cfg(unix)]
#[test]
fn login_account_trust_prewrite_writes_through_the_shared_config_link() {
    let default_home = tempdir().unwrap();
    let account = tempdir().unwrap();
    let shared = default_home.path().join("config.toml");
    fs::write(&shared, "model = \"gpt-5\"\n").unwrap();
    let link = account.path().join("config.toml");
    std::os::unix::fs::symlink(&shared, &link).unwrap();
    let mut ctx = login_account_context(account.path());
    ctx.yolo_mode = true;
    let data = tempdir().unwrap();
    ctx.data_dir = data.path().to_path_buf();

    CodexAdapter::ensure_yolo_local_project_trust(&ctx);

    // 备份落在原件旁边，并登记为我们写的（卸载时可删）。
    let backup = default_home.path().join("config.toml.bak");
    assert!(crate::config_backup::remove_own_backup(data.path(), &backup).unwrap());

    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the shared config link must survive the write"
    );
    let written = fs::read_to_string(&shared).unwrap();
    assert!(written.contains("trust_level"), "{written}");
    assert!(written.contains("model = \"gpt-5\""));
}

#[test]
fn trust_prewrite_is_disabled_outside_yolo_mode() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let original = "# user config\nmodel = \"gpt-5\"\n";
    fs::write(&config_path, original).unwrap();

    let changed = CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        false,
        None,
    )
    .unwrap();

    assert!(!changed);
    assert_eq!(fs::read_to_string(config_path).unwrap(), original);
}

#[test]
fn trust_prewrite_is_idempotent_and_preserves_existing_toml() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"# keep root comment
model = "gpt-5"

# keep project comment
[projects."/workspace/already-trusted"]
trust_level = "trusted"

[mcp_servers.fetch]
url = "https://example.com/mcp"
"#,
    )
    .unwrap();
    let trust_keys = vec![
        "/workspace/already-trusted".to_string(),
        "/workspace/new-project".to_string(),
    ];

    assert!(
        CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None).unwrap()
    );
    let first_write = fs::read_to_string(&config_path).unwrap();
    assert!(
        !CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None).unwrap()
    );
    let second_write = fs::read_to_string(&config_path).unwrap();

    assert_eq!(second_write, first_write);
    assert!(first_write.contains("# keep root comment"));
    assert!(first_write.contains("# keep project comment"));
    assert!(first_write.contains("[mcp_servers.fetch]"));
    let parsed = first_write.parse::<toml::Value>().unwrap();
    let projects = parsed
        .get("projects")
        .and_then(toml::Value::as_table)
        .unwrap();
    assert_eq!(projects.len(), 2);
    assert_eq!(
        projects["/workspace/new-project"]["trust_level"].as_str(),
        Some("trusted")
    );
}

#[test]
fn trust_prewrite_serializes_windows_and_wsl_project_keys() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let trust_keys = vec![
        r"D:\Work Trees\cc-book-wt-trust".to_string(),
        "/mnt/d/Work Trees/cc-book-wt-trust".to_string(),
    ];

    assert!(
        CodexAdapter::prewrite_trusted_projects_at(&config_path, &trust_keys, true, None).unwrap()
    );

    let parsed = fs::read_to_string(config_path)
        .unwrap()
        .parse::<toml::Value>()
        .unwrap();
    let projects = parsed
        .get("projects")
        .and_then(toml::Value::as_table)
        .unwrap();
    for trust_key in trust_keys {
        assert_eq!(
            projects[&trust_key]["trust_level"].as_str(),
            Some("trusted")
        );
    }
}

#[test]
fn trust_prewrite_preserves_explicit_untrusted_decision() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        "[projects.\"/workspace/project\"]\ntrust_level = \"untrusted\"\n",
    )
    .unwrap();

    assert!(!CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        true,
        None,
    )
    .unwrap());

    let parsed = fs::read_to_string(config_path)
        .unwrap()
        .parse::<toml::Value>()
        .unwrap();
    assert_eq!(
        parsed["projects"]["/workspace/project"]["trust_level"].as_str(),
        Some("untrusted")
    );
}

#[test]
fn trust_prewrite_marks_entries_and_backs_up_existing_config() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let original = "model = \"gpt-5\"\n";
    fs::write(&config_path, original).unwrap();

    assert!(CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        true,
        None,
    )
    .unwrap());

    let written = fs::read_to_string(&config_path).unwrap();
    assert!(
        written.contains("managed by cc-panes"),
        "trust entry must carry ownership marker: {written}"
    );
    // 首次改动前留底，且留的是改动前的原文
    let backup = fs::read_to_string(dir.path().join("config.toml.bak")).unwrap();
    assert_eq!(backup, original);

    // 再跑一次不重复备份（.bak 保留最早状态）
    assert!(!CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/project".to_string()],
        true,
        None,
    )
    .unwrap());
    assert_eq!(
        fs::read_to_string(dir.path().join("config.toml.bak")).unwrap(),
        original
    );
}

#[test]
fn cleanup_removes_only_marked_trust_entries() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    // 用户手写的 trust（无标记）+ CC-Panes 写入的 trust（经 prewrite 带标记）
    fs::write(
        &config_path,
        "[projects.\"/workspace/user-own\"]\ntrust_level = \"trusted\"\n",
    )
    .unwrap();
    assert!(CodexAdapter::prewrite_trusted_projects_at(
        &config_path,
        &["/workspace/ccpanes-added".to_string()],
        true,
        None,
    )
    .unwrap());

    assert!(CodexAdapter::remove_ccpanes_injections_at(&config_path).unwrap());

    let parsed = fs::read_to_string(&config_path)
        .unwrap()
        .parse::<toml::Value>()
        .unwrap();
    let projects = parsed
        .get("projects")
        .and_then(toml::Value::as_table)
        .unwrap();
    assert_eq!(
        projects["/workspace/user-own"]["trust_level"].as_str(),
        Some("trusted"),
        "user-owned trust must survive cleanup"
    );
    assert!(
        !projects.contains_key("/workspace/ccpanes-added"),
        "cc-panes trust entry must be removed entirely"
    );

    // 幂等：无残留可清时返回 false 且文件不动
    let before = fs::read_to_string(&config_path).unwrap();
    assert!(!CodexAdapter::remove_ccpanes_injections_at(&config_path).unwrap());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
}
