use super::*;

#[test]
fn credential_env_uses_host_scoped_basic_auth_header_not_url() {
    let env = git_https_credential_env("https://github.com/o/r.git", "user", "pat");
    assert_eq!(env.len(), 3);
    assert_eq!(env[0], ("GIT_CONFIG_COUNT".into(), "1".into()));
    // host 限定：跨主机 redirect 时不外发（对比裸 http.extraHeader）
    assert_eq!(
        env[1],
        (
            "GIT_CONFIG_KEY_0".into(),
            "http.https://github.com/.extraHeader".into()
        )
    );
    // base64("user:pat") = dXNlcjpwYXQ=
    assert_eq!(
        env[2],
        (
            "GIT_CONFIG_VALUE_0".into(),
            "Authorization: Basic dXNlcjpwYXQ=".into()
        )
    );
}

#[test]
fn credential_env_keeps_non_default_port_in_scope() {
    let env = git_https_credential_env("https://git.corp.example:8443/o/r.git", "u", "p");
    assert_eq!(
        env[1],
        (
            "GIT_CONFIG_KEY_0".into(),
            "http.https://git.corp.example:8443/.extraHeader".into()
        )
    );
}

#[test]
fn credential_env_empty_for_http_or_missing_creds() {
    assert!(git_https_credential_env("http://host/r.git", "u", "p").is_empty());
    assert!(git_https_credential_env("https://host/r.git", "", "p").is_empty());
    assert!(git_https_credential_env("https://host/r.git", "u", "").is_empty());
}

#[test]
fn prepare_auth_strips_embedded_userinfo_into_header() {
    let (clean_url, env) =
        prepare_git_clone_auth("https://user:s%40cret@github.com/o/r.git", None, None).unwrap();
    // URL 里的凭证被剥离，git 不会把口令写进 .git/config
    assert_eq!(clean_url, "https://github.com/o/r.git");
    assert_eq!(env.len(), 3);
    // percent-encoded 的口令解码后再进 Basic token: base64("user:s@cret")
    use base64::Engine;
    let expected = base64::engine::general_purpose::STANDARD.encode("user:s@cret".as_bytes());
    assert_eq!(env[2].1, format!("Authorization: Basic {expected}"));
}

#[test]
fn prepare_auth_explicit_fields_win_over_embedded() {
    let (clean_url, env) = prepare_git_clone_auth(
        "https://old:old@github.com/o/r.git",
        Some("newuser"),
        Some("newpass"),
    )
    .unwrap();
    assert_eq!(clean_url, "https://github.com/o/r.git");
    use base64::Engine;
    let expected = base64::engine::general_purpose::STANDARD.encode("newuser:newpass");
    assert_eq!(env[2].1, format!("Authorization: Basic {expected}"));
}

#[test]
fn prepare_auth_no_credentials_passes_url_through() {
    let (clean_url, env) =
        prepare_git_clone_auth("https://github.com/o/r.git", None, None).unwrap();
    assert_eq!(clean_url, "https://github.com/o/r.git");
    assert!(env.is_empty());
    // 空字符串字段视同未提供
    let (_, env) =
        prepare_git_clone_auth("https://github.com/o/r.git", Some(""), Some("")).unwrap();
    assert!(env.is_empty());
}

#[test]
fn prepare_auth_rejects_credentials_over_plain_http() {
    assert!(prepare_git_clone_auth("http://host/r.git", Some("u"), Some("p")).is_err());
    assert!(prepare_git_clone_auth("http://u:p@host/r.git", None, None).is_err());
    // 无凭证的 http 仍放行（validate_git_url 允许 http）
    assert!(prepare_git_clone_auth("http://host/r.git", None, None).is_ok());
}

#[test]
fn redact_git_url_masks_embedded_credentials() {
    assert_eq!(
        redact_git_url("https://user:token@github.com/o/r.git"),
        "https://***@github.com/o/r.git"
    );
    assert_eq!(
        redact_git_url("https://github.com/o/r.git"),
        "https://github.com/o/r.git"
    );
}

#[test]
fn test_output_with_timeout_success() {
    let output = output_with_timeout(Command::new("git").arg("--version"), Duration::from_secs(5));
    assert!(output.is_ok());
    let out = output.unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("git version"));
}

#[test]
fn output_with_timeout_drains_output_larger_than_pipe_capacity() {
    let temp = tempfile::tempdir().unwrap();
    let blob = temp.path().join("blob.bin");
    std::fs::write(&blob, vec![b'x'; 256 * 1024]).unwrap();

    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(temp.path())
        .status()
        .unwrap();
    assert!(init.success());
    let hash = Command::new("git")
        .args(["hash-object", "-w"])
        .arg(&blob)
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(hash.status.success());
    let hash = String::from_utf8(hash.stdout).unwrap();

    let output = output_with_timeout_limit(
        Command::new("git")
            .args(["cat-file", "blob", hash.trim()])
            .current_dir(temp.path()),
        Duration::from_secs(5),
        512 * 1024,
    )
    .unwrap();

    assert!(output.status.success());
    assert_eq!(output.stdout.len(), 256 * 1024);
}

#[test]
fn output_with_timeout_kills_command_when_combined_output_exceeds_limit() {
    let result = output_with_timeout_limit(
        Command::new("git").arg("--version"),
        Duration::from_secs(5),
        4,
    );

    let error = result.expect_err("output above the hard limit must fail");
    assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    assert!(error.to_string().contains("output limit"));
}

#[cfg(not(windows))]
#[test]
fn test_output_with_timeout_expires() {
    let result = output_with_timeout(Command::new("sleep").arg("10"), Duration::from_secs(1));
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
}

#[cfg(windows)]
#[test]
fn test_output_with_timeout_expires() {
    let result = output_with_timeout(
        Command::new("ping").args(["-n", "10", "127.0.0.1"]),
        Duration::from_secs(1),
    );
    assert!(result.is_err());
    let err = result.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
}

#[cfg(unix)]
#[test]
fn stdin_input_reaches_the_command_and_does_not_defeat_the_timeout() {
    // 大于管道缓冲，确认写端不阻塞读端。
    let input = vec![b'x'; 300_000];
    let output = output_with_stdin(
        &mut Command::new("cat"),
        input.clone(),
        Duration::from_secs(20),
    )
    .unwrap();
    assert_eq!(output.stdout, input);

    let started = Instant::now();
    let error = output_with_stdin(
        Command::new("sleep").arg("30"),
        input,
        Duration::from_millis(200),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}
