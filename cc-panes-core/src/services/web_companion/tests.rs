use super::*;

fn env_of(command: &std::process::Command, key: &str) -> Option<String> {
    command
        .get_envs()
        .find(|(name, _)| *name == key)
        .and_then(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()))
}

fn has_arg(command: &std::process::Command, arg: &str) -> bool {
    command.get_args().any(|value| value == arg)
}

/// 没有 daemon manifest（会话共享关闭或 daemon 还没起来）时，随附 web 也必须带 companion
/// 标记（Codex S2 审阅第 1 条）；S10 起 web 据此以 follower 打开共享库。
#[test]
fn companion_marker_is_set_even_without_a_daemon_manifest() {
    let dir = tempfile::tempdir().expect("temp dir");
    let manifest = dir.path().join("daemon-manifest.json");
    for daemon_expected in [false, true] {
        let mut command = std::process::Command::new("cc-panes-web");
        let addr = configure_companion_command(&mut command, &manifest, daemon_expected);
        assert_eq!(addr, None);
        assert_eq!(env_of(&command, WEB_COMPANION_ENV).as_deref(), Some("1"));
        assert_eq!(env_of(&command, APP_INSTANCE_ID_ENV), None);
        assert!(!has_arg(&command, "--daemon-manifest"));
    }
}

fn env_removed(command: &std::process::Command, key: &str) -> bool {
    command
        .get_envs()
        .any(|(name, value)| name == key && value.is_none())
}

/// A minimal daemon that answers `/api/health`, then `/api/daemon/status` with
/// `status_ok` deciding between 200 and 500, like a legacy daemon would.
fn probed_daemon_manifest(dir: &Path, status_ok: bool) -> (PathBuf, std::thread::JoinHandle<()>) {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let manifest = dir.join("daemon-manifest.json");
    std::fs::write(
        &manifest,
        serde_json::json!({"pid":1,"startedAt":1,"addr":addr,"token":"fixture-only"}).to_string(),
    )
    .unwrap();
    // Never hang the suite: give up if nobody probes within a few seconds.
    listener.set_nonblocking(true).unwrap();
    let peer = std::thread::Builder::new()
        .spawn(move || {
            for (path, ok) in [("/api/health", true), ("/api/daemon/status", status_ok)] {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(_) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(20))
                        }
                        Err(error) => panic!("{path} was never probed: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut request).unwrap() > 0);
                }
                assert!(request.starts_with(&format!("GET {path} ")), "{request}");
                let (code, body) = if !ok {
                    ("500 Internal Server Error", r#"{"error":"gone"}"#.to_owned())
                } else if path == "/api/health" {
                    ("200 OK", r#"{"status":"ok"}"#.to_owned())
                } else {
                    ("200 OK", serde_json::json!({"status":"ok","pid":1,"addr":addr,"version":"legacy","startedAt":1,"sessionCount":0}).to_string())
                };
                write!(stream, "HTTP/1.1 {code}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
            }
        })
        .unwrap();
    (manifest, peer)
}

#[test]
fn companion_marker_and_lease_identity_are_set_with_a_daemon_manifest() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (manifest, peer) = probed_daemon_manifest(dir.path(), true);
    let mut command = std::process::Command::new("cc-panes-web");
    assert!(configure_companion_command(&mut command, &manifest, true).is_some());
    peer.join().unwrap();
    assert_eq!(env_of(&command, WEB_COMPANION_ENV).as_deref(), Some("1"));
    assert_eq!(
        env_of(&command, APP_INSTANCE_ID_ENV).as_deref(),
        Some(crate::services::app_instance_id())
    );
    assert!(has_arg(&command, "--daemon-manifest"));
    assert!(!env_removed(&command, DAEMON_MANIFEST_ENV));
}

/// cc-panes-web exits unless its daemon passes both the health and the status
/// probe. A manifest left behind by a dead daemon, an unreadable one, or one
/// whose endpoint only half answers must not reach the child, not even through
/// an inherited environment variable.
#[test]
fn stale_or_unreadable_daemon_manifest_is_not_handed_to_the_child() {
    let dir = tempfile::tempdir().expect("temp dir");
    let manifest = dir.path().join("daemon-manifest.json");
    let dead = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let check = |command: &std::process::Command| {
        assert_eq!(env_of(command, WEB_COMPANION_ENV).as_deref(), Some("1"));
        assert_eq!(env_of(command, APP_INSTANCE_ID_ENV), None);
        assert!(!has_arg(command, "--daemon-manifest"));
        assert!(env_removed(command, DAEMON_MANIFEST_ENV));
    };
    for content in [
        serde_json::json!({"pid":1,"startedAt":1,"addr":dead,"token":"fixture-only"}).to_string(),
        "{}".to_owned(),
    ] {
        std::fs::write(&manifest, content).unwrap();
        let mut command = std::process::Command::new("cc-panes-web");
        command.env(DAEMON_MANIFEST_ENV, &manifest);
        assert_eq!(
            configure_companion_command(&mut command, &manifest, true),
            None
        );
        check(&command);
    }
    let half = tempfile::tempdir().expect("temp dir");
    let (manifest, peer) = probed_daemon_manifest(half.path(), false);
    let mut command = std::process::Command::new("cc-panes-web");
    assert_eq!(
        configure_companion_command(&mut command, &manifest, true),
        None
    );
    peer.join().unwrap();
    check(&command);
}

#[test]
fn the_web_ownership_lock_reports_whether_anyone_runs_web() {
    let root = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(root.path().to_owned(), None);
    assert!(ownership_free(&paths.runtime_dir()));
    let held = Ownership::try_acquire(&paths).unwrap();
    assert!(!ownership_free(&paths.runtime_dir()));
    drop(held);
    assert!(ownership_free(&paths.runtime_dir()));
}

#[test]
fn web_restarts_only_when_running_against_a_different_daemon() {
    // 没在跑：不管 daemon 怎么变都不用重启
    assert!(!web_needs_restart_for_daemon(
        false,
        Some("127.0.0.1:1"),
        "127.0.0.1:2"
    ));
    // 还连着同一个 daemon
    assert!(!web_needs_restart_for_daemon(
        true,
        Some("127.0.0.1:2"),
        "127.0.0.1:2"
    ));
    // daemon 换了地址（v0.13.6 的现场：54758 → 54807）
    assert!(web_needs_restart_for_daemon(
        true,
        Some("127.0.0.1:54758"),
        "127.0.0.1:54807"
    ));
    // 拉起时还没有 daemon，现在有了
    assert!(web_needs_restart_for_daemon(true, None, "127.0.0.1:2"));
}

#[test]
fn lan_binding_requires_auth_to_be_configured() {
    let mut settings = WebAccessSettings {
        allow_lan: true,
        auth_enabled: true,
        ..WebAccessSettings::default()
    };
    assert_eq!(desired_bind_host(&settings), "127.0.0.1");

    settings.password_salt = Some("00".into());
    settings.password_hash = Some("hash".into());
    assert_eq!(desired_bind_host(&settings), "0.0.0.0");
}

#[test]
fn allow_devices_binds_all_interfaces_without_password() {
    let settings = WebAccessSettings {
        allow_devices: true,
        ..WebAccessSettings::default()
    };
    assert_eq!(desired_bind_host(&settings), "0.0.0.0");
}

#[test]
fn early_exit_message_keeps_last_stderr_lines() {
    let lines: Vec<String> = ["", "a", "b", "c", "Error: refusing to bind", "  "]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(
        early_exit_message("exit status: 1", lines.iter()),
        "Web access server exited during startup (exit status: 1): b | c | Error: refusing to bind"
    );
    assert_eq!(
        early_exit_message("exit status: 1", std::iter::empty()),
        "Web access server exited during startup (exit status: 1)"
    );
}

#[cfg(unix)]
#[test]
fn probe_reports_child_that_exits_immediately() {
    let mut child = std::process::Command::new("sh")
        .args(["-c", "echo 'Error: boom' >&2; exit 3"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let tail = spawn_stderr_drain(&mut child);
    let error = probe_early_exit(&mut child, &tail).expect("must report early exit");
    assert!(error.contains("Error: boom"), "{error}");
    assert!(error.contains('3'), "{error}");
}

#[cfg(unix)]
#[test]
fn probe_passes_child_that_keeps_running() {
    let mut child = std::process::Command::new("sleep")
        .arg("5")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let tail = spawn_stderr_drain(&mut child);
    assert!(probe_early_exit(&mut child, &tail).is_none());
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn host_lock_spans_ports_and_releases_on_shutdown() {
    let root = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_config_dir(root.path().to_owned(), None);
    let first = Ownership::try_acquire(&paths).unwrap();
    assert_eq!(
        Ownership::try_acquire(&paths).err().unwrap().code(),
        Some("WEB_BUSY")
    );
    drop(first);
    assert!(Ownership::try_acquire(&paths).is_ok());
}

#[test]
fn local_url_uses_loopback() {
    assert_eq!(local_url(18080), "http://127.0.0.1:18080/");
}

#[test]
fn no_implicit_background_listener_or_extra_remote_permission() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config.toml");
    assert!(Policy::read(&path).is_err());
    std::fs::write(&path, "[orchestrator]\nhost='auto'\n").unwrap();
    let defaults = Policy::read(&path).unwrap();
    assert!(defaults.web.enabled);
    assert!(!defaults.auto);
    assert!(!defaults.web.allow_devices && !defaults.web.allow_remote_force_adopt);
    // Hand-written raw keys, even remote access, are not the background grant.
    std::fs::write(
        &path,
        "[orchestrator]\nhost='auto'\n[webAccess]\nenabled=true\nallowDevices=true\nallowLan=true\n",
    )
    .unwrap();
    assert!(!Policy::read(&path).unwrap().auto);
    std::fs::write(
        &path,
        "[orchestrator]\nhost='auto'\n[orchestrator.background]\nweb=true\n[webAccess]\nenabled=true\nport=1\n",
    )
    .unwrap();
    let granted = Policy::read(&path).unwrap();
    assert!(granted.auto && granted.web.enabled);
    assert_eq!(desired_bind_host(&granted.web), "127.0.0.1");
    std::fs::write(
        &path,
        "[orchestrator.background]\nweb=true\n[webAccess]\nenabled=true\n",
    )
    .unwrap();
    assert!(
        !Policy::read(&path).unwrap().auto,
        "desktop host never delegates"
    );
    std::fs::write(&path, "[webAccess]\nenabled=false\nallowDevices=true\n").unwrap();
    assert!(!Policy::read(&path).unwrap().web.enabled);
    std::fs::write(&path, "[webAccess]\nenabled=[]\n").unwrap();
    assert!(Policy::read(&path).is_err());
}

#[test]
fn a_generic_settings_save_is_never_a_headless_web_request() {
    use crate::models::orchestrator_settings::BackgroundChanges;
    use crate::services::SettingsService;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config.toml");
    let service = SettingsService::new_with_config_path(path.clone());
    let mut settings = service.get_settings();
    settings.orchestrator.host = "auto".into();
    settings.orchestrator.background.web = true;
    settings.web_access.allow_devices = true;
    // Host is a desktop preference, granted only through an explicit change.
    service
        .update_desktop_settings(
            settings.clone(),
            serde_json::from_str(r#"{"host":"auto"}"#).unwrap(),
            |_, _| Ok(()),
        )
        .unwrap();
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("enabled = true"));
    assert!(!Policy::read(&path).unwrap().auto);
    service
        .update_preserving_background(settings.clone())
        .unwrap();
    assert!(!Policy::read(&path).unwrap().auto);
    service.update_settings(settings.clone()).unwrap();
    assert!(!Policy::read(&path).unwrap().auto);
    let grant: BackgroundChanges = serde_json::from_str(r#"{"web":true}"#).unwrap();
    service
        .update_desktop_settings(service.get_settings(), grant, |_, _| Ok(()))
        .unwrap();
    assert!(Policy::read(&path).unwrap().auto);
    let revoke: BackgroundChanges = serde_json::from_str(r#"{"web":false}"#).unwrap();
    service
        .update_desktop_settings(service.get_settings(), revoke, |_, _| Ok(()))
        .unwrap();
    assert!(!Policy::read(&path).unwrap().auto);
    // A stale snapshot that still holds the grant cannot resurrect it.
    service.update_settings(settings).unwrap();
    assert!(!Policy::read(&path).unwrap().auto);
}

#[test]
fn management_api_never_accepts_lease_identity_or_bind_policy() {
    for body in [
        serde_json::json!({"op":"start","appInstanceId":"stale-desktop"}),
        serde_json::json!({"op":"start","allowDevices":true}),
        serde_json::json!({"op":"start","port":2}),
    ] {
        assert!(serde_json::from_value::<Operation>(body).is_err());
    }
    assert_eq!(
        serde_json::to_value(Operation::Status {}).unwrap(),
        serde_json::json!({"op":"status"})
    );
}
