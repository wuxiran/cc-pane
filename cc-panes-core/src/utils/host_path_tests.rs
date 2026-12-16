use super::*;

fn temp_test_path(kind: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "cc-panes-host-path-{kind}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos()
    ))
}

#[test]
fn local_windows_path_is_platform_mismatch_on_unix_host() {
    let error = classify_launch_cwd_for_host(r"D:\repo", LaunchRuntime::Local, HostPlatform::Unix)
        .expect_err("Windows path must be rejected on a Unix host");

    assert_eq!(error.code(), Some(EC::PATH_PLATFORM_MISMATCH));
}

#[test]
fn ssh_launch_skips_local_path_classification() {
    assert!(classify_launch_cwd_for_host(
        r"D:\missing\remote-project",
        LaunchRuntime::Ssh,
        HostPlatform::Unix,
    )
    .is_ok());
}

#[test]
fn wsl_launch_is_explicitly_unsupported_on_unix_host() {
    let error = classify_launch_cwd_for_host("/repo", LaunchRuntime::Wsl, HostPlatform::Unix)
        .expect_err("WSL must be rejected before generic path validation");

    assert_eq!(error.code(), Some(EC::WSL_UNSUPPORTED));
}

#[test]
fn spawn_cwd_rejects_missing_directory() {
    let path = temp_test_path("missing");
    let error = validate_spawn_cwd(&path).expect_err("missing cwd must be rejected");

    assert_eq!(error.code(), Some(EC::PATH_NOT_FOUND));
}

#[test]
fn spawn_cwd_rejects_regular_file() {
    let path = temp_test_path("file");
    std::fs::write(&path, b"not a directory").expect("create test file");

    let error = validate_spawn_cwd(&path).expect_err("file cwd must be rejected");
    std::fs::remove_file(&path).expect("remove test file");

    assert_eq!(error.code(), Some(EC::PATH_NOT_DIRECTORY));
}

#[test]
fn spawn_cwd_accepts_existing_directory() {
    let path = temp_test_path("directory");
    std::fs::create_dir(&path).expect("create test directory");

    let result = validate_spawn_cwd(&path);
    std::fs::remove_dir(&path).expect("remove test directory");

    assert!(result.is_ok());
}
