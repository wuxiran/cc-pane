use super::*;

#[test]
fn wsl_trust_keys_follow_codex_worktree_gitdir_resolution() {
    let cwd = "/mnt/d/04_workspace_rust/cc-book-wt-trust";

    assert_eq!(
        CodexAdapter::wsl_project_trust_keys(
            cwd,
            Some("gitdir: D:/04_workspace_rust/cc-book/.git/worktrees/cc-book-wt-trust\n"),
        ),
        // 盘符 gitdir 先转成 WSL 视角，不再拼成 `{cwd}/D:/...` 的脏 key
        vec![
            cwd.to_string(),
            "/mnt/d/04_workspace_rust/cc-book".to_string(),
        ]
    );
    assert_eq!(
        CodexAdapter::wsl_project_trust_keys(
            cwd,
            Some("gitdir: \\\\wsl.localhost\\Ubuntu\\home\\u\\cc-book\\.git\\worktrees\\wt\n"),
        ),
        vec![cwd.to_string(), "/home/u/cc-book".to_string()]
    );
    assert_eq!(
        CodexAdapter::wsl_project_trust_keys(
            cwd,
            Some("gitdir: /mnt/d/04_workspace_rust/cc-book/.git/worktrees/cc-book-wt-trust\n",),
        ),
        vec![
            cwd.to_string(),
            "/mnt/d/04_workspace_rust/cc-book".to_string(),
        ]
    );
}

#[test]
fn dirty_wsl_trust_keys_are_detected() {
    for dirty in [
        "/mnt/d/wt/D:/04_workspace_rust/cc-book",
        "/x/D:/y",
        "/x/D:",
        "/mnt/c/mnt/d",
        "/mnt/c/mnt/d/repo",
    ] {
        assert!(CodexAdapter::is_dirty_wsl_trust_key(dirty), "{dirty}");
    }
    for clean in [
        "/mnt/d/04_workspace_rust/cc-book",
        "/home/u/mnt/a/foo",
        "/home/u/repo",
        "/mnt/c",
        "/mnt/data/mnt/d",
    ] {
        assert!(!CodexAdapter::is_dirty_wsl_trust_key(clean), "{clean}");
    }
}

#[test]
fn wsl_trust_keys_never_emit_dirty_keys() {
    // 相对 gitdir 解析出带盘符的路径时，护栏拦下，只保留 cwd 本身
    let keys = CodexAdapter::wsl_project_trust_keys(
        "/mnt/d/wt",
        Some("gitdir: ../x/D:/repo/.git/worktrees/wt\n"),
    );
    assert_eq!(keys, vec!["/mnt/d/wt".to_string()]);
}

#[test]
fn cleanup_removes_only_marked_dirty_trust_keys_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"model = "gpt-5"

[projects."/mnt/d/wt/D:/04_workspace_rust/cc-book"]
trust_level = "trusted" # managed by cc-panes

[projects."/mnt/c/mnt/d"]
trust_level = "trusted"

[projects."/mnt/d/04_workspace_rust/cc-book"]
trust_level = "trusted" # managed by cc-panes
"#,
    )
    .unwrap();

    assert_eq!(
        CodexAdapter::cleanup_dirty_wsl_trust_keys_at(&config_path).unwrap(),
        1
    );
    let written = fs::read_to_string(&config_path).unwrap();
    assert!(!written.contains("/mnt/d/wt/D:/"));
    assert!(
        written.contains(r#"[projects."/mnt/c/mnt/d"]"#),
        "unmarked dirty key is kept"
    );
    assert!(written.contains(r#"[projects."/mnt/d/04_workspace_rust/cc-book"]"#));
    assert!(written.contains(r#"model = "gpt-5""#));

    let backups = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("config.toml.bak-")
        })
        .count();
    assert_eq!(backups, 1);

    // 幂等：再跑一次没有可删的，不再写文件、不再备份
    assert_eq!(
        CodexAdapter::cleanup_dirty_wsl_trust_keys_at(&config_path).unwrap(),
        0
    );
}
