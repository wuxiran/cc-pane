use super::*;
use std::cmp::Ordering;

#[test]
fn version_compare_is_numeric_not_lexicographic() {
    assert_eq!(
        compare_version_dir_names("v9.0.0", "v20.11.1"),
        Ordering::Less
    );
    assert_eq!(
        compare_version_dir_names("v20.9.0", "v20.11.1"),
        Ordering::Less
    );
    assert_eq!(
        compare_version_dir_names("v20.11.1", "v20.11.1"),
        Ordering::Equal
    );
    assert_eq!(
        compare_version_dir_names("18.0.0", "v9.9.9"),
        Ordering::Greater
    );
    // 缺段按 0
    assert_eq!(compare_version_dir_names("v20", "v20.0.0"), Ordering::Equal);
}

#[test]
fn version_compare_tolerates_non_numeric_names() {
    // 畸形目录名不 panic，且有稳定序（非数字段退回字符串比较）
    assert_eq!(
        compare_version_dir_names("system", "system"),
        Ordering::Equal
    );
    let _ = compare_version_dir_names("system", "v20.11.1");
    let _ = compare_version_dir_names("v20.beta.1", "v20.0.1");
}

#[test]
fn nvm_bin_dirs_sorted_semver_descending_and_filtered() {
    let versions = tempfile::tempdir().expect("versions dir");
    for name in ["v9.0.0", "v20.11.1", "v20.9.0"] {
        std::fs::create_dir_all(versions.path().join(name).join("bin")).expect("bin dir");
    }
    // 无 bin 子目录的版本要被过滤
    std::fs::create_dir_all(versions.path().join("v1.0.0")).expect("binless version");

    let bins = nvm_node_bin_dirs(versions.path());

    let names: Vec<_> = bins
        .iter()
        .map(|bin| {
            bin.parent()
                .and_then(|p| p.file_name())
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names, ["v20.11.1", "v20.9.0", "v9.0.0"]);
}

#[test]
fn nvm_bin_dirs_missing_root_returns_empty() {
    assert!(nvm_node_bin_dirs(Path::new("/definitely/not/here")).is_empty());
}

#[test]
fn extra_unix_tool_dirs_cover_common_package_managers() {
    let home = Path::new("/home/tester");
    let dirs = extra_unix_tool_dirs_with(home, None, None);
    for expected in [
        "/home/tester/.bun/bin",
        "/home/tester/Library/pnpm",
        "/home/tester/.volta/bin",
        "/home/tester/.asdf/shims",
    ] {
        assert!(
            dirs.iter().any(|d| d == Path::new(expected)),
            "missing {expected} in {dirs:?}"
        );
    }
    // fnm 默认位置 + aliases/default/bin 稳定入口
    assert!(dirs
        .iter()
        .any(|d| d.ends_with(Path::new("fnm/aliases/default/bin"))
            || d.ends_with(Path::new("fnm\\aliases\\default\\bin"))));
}

#[test]
fn extra_unix_tool_dirs_honor_env_overrides() {
    let home = Path::new("/home/tester");
    let dirs = extra_unix_tool_dirs_with(
        home,
        Some(PathBuf::from("/custom/pnpm")),
        Some(PathBuf::from("/custom/fnm")),
    );
    assert!(dirs.iter().any(|d| d == Path::new("/custom/pnpm")));
    assert!(dirs.iter().any(|d| d == Path::new("/custom/fnm")));
    assert!(dirs
        .iter()
        .any(|d| d.starts_with("/custom/fnm") && d.ends_with("bin")));
}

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

#[cfg(windows)]
#[test]
fn windows_user_cli_dirs_include_grok_default_and_override() {
    let home = Path::new(r"C:\Users\tester");
    let dirs = windows_user_cli_dirs(home, Some(std::ffi::OsStr::new(r"D:\Tools\grok")));

    assert!(dirs.contains(&home.join(".grok").join("bin")));
    assert!(dirs.contains(&PathBuf::from(r"D:\Tools\grok\bin")));
    assert!(dirs.contains(&home.join("AppData").join("Roaming").join("npm")));
    // omp 的两个官方安装落点都要能被运行中的应用探测到。
    assert!(dirs.contains(&home.join("AppData").join("Local").join("omp")));
    // Antigravity CLI 官方安装器落点 %LOCALAPPDATA%\agy\bin。
    assert!(dirs.contains(&home.join("AppData").join("Local").join("agy").join("bin")));
}

#[test]
fn candidate_dirs_probe_bun_global_bin_without_path() {
    // bun 安装器只写用户 PATH；已经启动的桌面应用看不到更新，
    // 所以 ~/.bun/bin 必须独立于 PATH 兜底探测。断言用 existence
    // 过滤前的清单：CI 机器没装 bun，目录不存在属正常。
    let home = dirs::home_dir().expect("home directory");
    assert!(home_fallback_cli_dirs(&home).contains(&home.join(".bun").join("bin")));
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
