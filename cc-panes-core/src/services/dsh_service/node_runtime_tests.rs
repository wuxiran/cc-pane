use super::*;

#[test]
fn parses_node_version_output() {
    assert_eq!(parse_version("v26.13.1"), Some((26, 13, 1)));
    assert_eq!(parse_version("24.22.3-rc.1"), Some((24, 22, 3)));
    assert_eq!(parse_version("node"), None);
}

#[test]
fn rc_range_rejects_the_node_that_shadowed_it_on_path() {
    // 实测：daemon PATH 上排第一的是 v24.8.0，dsh 0.2.2-rc.5 要 >=24.9.0。
    assert_eq!(satisfies("v24.8.0", ">=24.9.0"), Some(false));
    assert_eq!(satisfies("v24.9.0", ">=24.9.0"), Some(true));
    assert_eq!(satisfies("v26.13.1", ">=24.9.0"), Some(true));
}

#[test]
fn alpha_range_with_caret_and_alternatives() {
    let range = "^24.22.3 || >=26.13.1";
    assert_eq!(satisfies("v24.22.3", range), Some(true));
    assert_eq!(satisfies("v24.30.0", range), Some(true));
    assert_eq!(satisfies("v24.22.2", range), Some(false));
    assert_eq!(satisfies("v25.0.0", range), Some(false));
    assert_eq!(satisfies("v26.13.0", range), Some(false));
    assert_eq!(satisfies("v26.13.1", range), Some(true));
    assert_eq!(satisfies("v28.0.0", range), Some(true));
}

#[test]
fn conjunctions_tilde_and_partials() {
    assert_eq!(satisfies("v22.1.0", ">=20 <23"), Some(true));
    assert_eq!(satisfies("v23.0.0", ">=20 <23"), Some(false));
    assert_eq!(satisfies("v20.19.5", "~20.19.0"), Some(true));
    assert_eq!(satisfies("v20.20.0", "~20.19.0"), Some(false));
    assert_eq!(satisfies("v24.1.0", "24"), Some(true));
    assert_eq!(satisfies("v24.1.0", "24.x"), Some(true));
    assert_eq!(satisfies("v25.1.0", "24.x"), Some(false));
    assert_eq!(satisfies("v24.1.0", "*"), Some(true));
}

#[test]
fn unreadable_range_does_not_block() {
    assert_eq!(satisfies("v24.1.0", ">=banana"), None);
}

#[cfg(unix)]
#[test]
fn finds_package_through_the_npm_bin_symlink() {
    let root = tempfile::tempdir().unwrap();
    let pkg = root.path().join("lib/node_modules/@deepseek-ai/dsh");
    std::fs::create_dir_all(pkg.join("lib")).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5","engines":{"node":">=24.9.0"}}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("lib/bin.js"), "#!/usr/bin/env node\n").unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(
        "../lib/node_modules/@deepseek-ai/dsh/lib/bin.js",
        bin.join("dsh"),
    )
    .unwrap();

    let found = find_package(&bin.join("dsh")).expect("package");
    assert_eq!(found.version.as_deref(), Some("0.2.2-rc.5"));
    assert_eq!(found.node_range.as_deref(), Some(">=24.9.0"));
    assert!(found.dir.ends_with("@deepseek-ai/dsh"));
}

#[cfg(unix)]
#[test]
fn no_qualifying_node_is_a_clear_error_not_a_crash_later() {
    let root = tempfile::tempdir().unwrap();
    let pkg = root.path().join("lib/node_modules/@deepseek-ai/dsh");
    std::fs::create_dir_all(pkg.join("lib")).unwrap();
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"@deepseek-ai/dsh","engines":{"node":">=99.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(pkg.join("lib/bin.js"), "").unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(
        "../lib/node_modules/@deepseek-ai/dsh/lib/bin.js",
        bin.join("dsh"),
    )
    .unwrap();
    let shim = bin.join("dsh");
    let error = resolve_dsh_command(Some(shim.to_str().unwrap())).unwrap_err();
    assert!(error.contains("dsh 需要 Node >=99.0.0，当前"), "{error}");
}

#[test]
fn foreign_package_json_is_not_mistaken_for_dsh() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("package.json"), r#"{"name":"other"}"#).unwrap();
    assert_eq!(read_package(root.path()), None);
}

#[test]
fn child_path_puts_the_chosen_node_first_without_duplicates() {
    let node_bin = PathBuf::from(if cfg!(windows) {
        r"C:\node26"
    } else {
        "/opt/node26/bin"
    });
    let command = DshCommand {
        program: node_bin.join(node_file_name()),
        prefix_args: vec!["bin.js".into()],
        node_bin_dir: Some(node_bin.clone()),
        node_version: Some("v26.13.1".into()),
        dsh_version: None,
    };
    let path = command.child_path().unwrap();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    assert_eq!(dirs[0], node_bin);
    assert_eq!(dirs.iter().filter(|d| **d == node_bin).count(), 1);
}

/// 本机实测：`cargo test -p cc-panes-core live_dsh_resolution -- --ignored --nocapture`。
#[test]
#[ignore = "needs a real dsh install"]
fn live_dsh_resolution() {
    println!("{:#?}", resolve_dsh_command(None));
}
