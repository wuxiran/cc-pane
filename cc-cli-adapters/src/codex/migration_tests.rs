use super::*;
use tempfile::tempdir;

#[cfg(windows)]
#[test]
fn wsl_migration_attempt_guard_is_once_per_distro() {
    // 用测试独有的 distro 名，避免与同进程其他测试互相污染进程级静态
    let d1 = format!("test-distro-{}", std::process::id());
    let d2 = format!("{d1}-other");

    assert!(!CodexAdapter::wsl_migration_already_attempted(&d1));
    assert!(CodexAdapter::wsl_migration_already_attempted(&d1));
    // 不同 distro 互不影响
    assert!(!CodexAdapter::wsl_migration_already_attempted(&d2));
    assert!(CodexAdapter::wsl_migration_already_attempted(&d2));
}

#[test]
fn stale_global_ccpanes_config_is_removed_with_backup() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"# keep root comment
model = "gpt-5"

[mcp_servers.fetch]
url = "http://127.0.0.1:3000/mcp"

# stale CC-Panes entry
[mcp_servers.ccpanes]
bearer_token_env_var = "CC_PANES_API_TOKEN"
url = "http://127.0.0.1:37123/mcp?token=redacted"
"#,
    )
    .unwrap();

    assert!(CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(&config_path, None).unwrap());

    let migrated = fs::read_to_string(&config_path).unwrap();
    assert!(migrated.contains("# keep root comment"));
    assert!(migrated.contains("[mcp_servers.fetch]"));
    assert!(!migrated.contains("[mcp_servers.ccpanes]"));
    assert!(!migrated.contains("CC_PANES_API_TOKEN"));

    let backup_path = CodexAdapter::sibling_path_with_suffix(&config_path, ".bak");
    let backup = fs::read_to_string(backup_path).unwrap();
    assert!(backup.contains("[mcp_servers.ccpanes]"));
    assert!(backup.contains("CC_PANES_API_TOKEN"));
}

/// 迁移以前会用 `fs::copy` 覆盖用户自己的 `config.toml.bak`。
#[test]
fn stale_migration_keeps_an_existing_user_backup() {
    let dir = tempdir().unwrap();
    let data = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    let backup_path = dir.path().join("config.toml.bak");
    fs::write(
        &config_path,
        "[mcp_servers.ccpanes]\nbearer_token_env_var = \"CC_PANES_API_TOKEN\"\n",
    )
    .unwrap();
    fs::write(&backup_path, "# mine\n").unwrap();

    assert!(CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(
        &config_path,
        Some(data.path())
    )
    .unwrap());

    assert!(!fs::read_to_string(&config_path)
        .unwrap()
        .contains("ccpanes"));
    assert_eq!(fs::read_to_string(&backup_path).unwrap(), "# mine\n");
    assert!(!crate::config_backup::remove_own_backup(data.path(), &backup_path).unwrap());
}

#[test]
fn non_matching_global_ccpanes_config_is_preserved() {
    let dir = tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"[mcp_servers.ccpanes]
url = "https://example.com/mcp"
bearer_token_env_var = "USER_TOKEN"
"#,
    )
    .unwrap();

    assert!(!CodexAdapter::migrate_stale_global_ccpanes_mcp_config_at(&config_path, None).unwrap());

    let migrated = fs::read_to_string(&config_path).unwrap();
    assert!(migrated.contains("[mcp_servers.ccpanes]"));
    assert!(migrated.contains("USER_TOKEN"));
    assert!(!CodexAdapter::sibling_path_with_suffix(&config_path, ".bak").exists());
}

#[test]
fn copy_sessions_tree_migrates_by_relative_path_and_skips_existing() {
    let legacy = tempdir().unwrap();
    let real = tempdir().unwrap();

    // 旧隔离目录的 sessions 子树：sessions/2026/05/30/rollout-a.jsonl
    let leg_day = legacy.path().join("2026").join("05").join("30");
    fs::create_dir_all(&leg_day).unwrap();
    fs::write(leg_day.join("rollout-a.jsonl"), "legacy-a").unwrap();
    fs::write(leg_day.join("rollout-b.jsonl"), "legacy-b").unwrap();

    // 真实 home 已存在同相对路径的 rollout-b（内容不同），迁移须跳过、不覆盖
    let real_day = real.path().join("2026").join("05").join("30");
    fs::create_dir_all(&real_day).unwrap();
    fs::write(real_day.join("rollout-b.jsonl"), "REAL-b").unwrap();

    CodexAdapter::copy_sessions_tree(legacy.path(), real.path());

    // 新文件按原相对路径补齐
    assert_eq!(
        fs::read_to_string(real_day.join("rollout-a.jsonl")).unwrap(),
        "legacy-a"
    );
    // 已存在的不被覆盖
    assert_eq!(
        fs::read_to_string(real_day.join("rollout-b.jsonl")).unwrap(),
        "REAL-b"
    );
}
