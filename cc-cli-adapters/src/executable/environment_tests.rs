use super::*;

#[test]
fn split_path_dirs_takes_last_pathlike_line_and_dedupes() {
    // login shell 的招呼语/会话恢复提示要被跳过，取最后的 PATH 行
    let raw = "Restored session: Wed Aug 6\nWelcome!\n/opt/homebrew/bin:/usr/bin:/opt/homebrew/bin:/usr/local/bin\n";
    let dirs = split_path_dirs(raw);
    assert_eq!(
        dirs,
        vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/usr/local/bin"),
        ]
    );
    assert!(split_path_dirs("").is_empty());
    assert!(split_path_dirs("banner only\n").is_empty());
}

#[test]
fn login_shell_prefers_env_then_platform_default() {
    assert_eq!(
        login_shell_from(Some("/usr/local/bin/fish")),
        "/usr/local/bin/fish"
    );
    let fallback = login_shell_from(None);
    let fallback_empty = login_shell_from(Some(""));
    let fallback_blank = login_shell_from(Some("   "));
    #[cfg(target_os = "macos")]
    {
        assert_eq!(fallback, "/bin/zsh");
    }
    #[cfg(not(target_os = "macos"))]
    {
        assert_eq!(fallback, "/bin/sh");
    }
    assert_eq!(fallback_empty, fallback);
    assert_eq!(fallback_blank, fallback);
}

// ===== 陈旧环境自愈（daemon 的 PATH 是启动快照，装完 CLI 它看不见）=====

#[test]
fn registry_variables_expand_when_known_and_stay_literal_when_not() {
    std::env::set_var("CCPANES_TEST_EXPAND_DIR", "C:\\expanded");
    let expanded = expand_registry_variables(
        "%CCPANES_TEST_EXPAND_DIR%\\bin;%CCPANES_TEST_MISSING_DIR%\\x;C:\\plain",
    );
    std::env::remove_var("CCPANES_TEST_EXPAND_DIR");

    assert_eq!(
        expanded,
        "C:\\expanded\\bin;%CCPANES_TEST_MISSING_DIR%\\x;C:\\plain"
    );
}

#[test]
fn registry_variables_pass_lone_percent_through() {
    assert_eq!(expand_registry_variables("C:\\100%\\dir"), "C:\\100%\\dir");
    assert_eq!(expand_registry_variables("%%"), "%%");
    assert_eq!(expand_registry_variables(""), "");
}

#[test]
fn environment_snapshot_freshness_is_bounded_by_the_interval() {
    assert!(is_environment_snapshot_fresh(Duration::ZERO));
    assert!(is_environment_snapshot_fresh(
        ENVIRONMENT_REFRESH_INTERVAL / 2
    ));
    assert!(!is_environment_snapshot_fresh(ENVIRONMENT_REFRESH_INTERVAL));
    assert!(!is_environment_snapshot_fresh(
        ENVIRONMENT_REFRESH_INTERVAL * 2
    ));
}
