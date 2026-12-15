use super::*;
use cc_panes_core::{repository::Database, utils::atomic_file::write_atomic};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread,
    time::Instant,
};

fn port() -> u16 {
    loop {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        if !matches!(port, 18080 | 47821 | 47822) {
            return port;
        }
    }
}

fn wait<T>(description: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timeout waiting for {description}"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn old_daemon_retains_desktop_ownership_and_lost_status_does_not_trigger_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let path = temp.path().join("daemon-manifest.json");
    fs::write(
        &path,
        serde_json::json!({"pid":42,"startedAt":1,"addr":addr,"token":"fixture-only"}).to_string(),
    )
    .unwrap();
    let peer = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut request).unwrap() > 0);
        }
        assert!(request.starts_with("GET /api/daemon/status "));
        let body=serde_json::json!({"status":"ok","pid":42,"addr":addr,"version":"legacy","startedAt":1,"sessionCount":0}).to_string();
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
    });
    let mut link = Link {
        manifest: Some(path),
        ..Default::default()
    };
    assert!(link
        .remote(&WebChild::default(), Operation::Attach {})
        .unwrap()
        .is_none());
    peer.join().unwrap();
    link.remote = Some(addr.to_string());
    assert!(link
        .remote(&WebChild::default(), Operation::Attach {})
        .is_err());
}

fn dead_manifest(dir: &Path) -> PathBuf {
    // Bind then drop so nothing listens on the recorded address.
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let path = dir.join("daemon-manifest.json");
    fs::write(
        &path,
        serde_json::json!({"pid":42,"startedAt":1,"addr":addr,"token":"fixture-only"}).to_string(),
    )
    .unwrap();
    path
}

#[test]
fn stale_manifest_of_a_dead_daemon_falls_back_to_the_desktop() {
    let temp = tempfile::tempdir().unwrap();
    let mut link = Link {
        manifest: Some(dead_manifest(temp.path())),
        ..Default::default()
    };
    for op in [
        Operation::Status {},
        Operation::Attach {},
        Operation::Stop {},
    ] {
        assert!(link.remote(&WebChild::default(), op).unwrap().is_none());
    }
    assert!(link.client().unwrap().is_none());
    let web = WebAccessLifecycle {
        link: Mutex::new(link),
        ..Default::default()
    };
    let settings = WebAccessSettings::default();
    assert!(!web.status(&settings).unwrap().running);
    assert!(!web.stop(&settings).unwrap().running);
}

#[test]
fn failed_remote_stop_is_reported_and_not_recorded_as_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let path = dead_manifest(temp.path());
    let addr = TerminalDaemonClient::from_manifest_path(&path)
        .unwrap()
        .addr()
        .to_owned();
    let web = WebAccessLifecycle {
        link: Mutex::new(Link {
            manifest: Some(path),
            remote: Some(addr),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(web.stop(&WebAccessSettings::default()).is_err());
    assert!(!web.lock().stopped);
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn start_daemon(dir: &Path, config: &Path, web_port: u16) -> ChildGuard {
    let mut command = Command::new(std::env::var_os("CCPANES_TEST_DAEMON_BINARY").unwrap());
    command
        .env_clear()
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    for name in ["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        command.env(name, dir);
    }
    let mut orch = port();
    while orch == web_port {
        orch = port()
    }
    command
        .env("CCPANES_CONFIG_DIR", dir.join("config"))
        .env(
            "CCPANES_WEB_BIN",
            std::env::var_os("CCPANES_TEST_WEB_BINARY").unwrap(),
        )
        .env("CCPANES_WEB_LOOPBACK_ONLY", "1")
        .args(["--host", "127.0.0.1", "--port", "0", "--runtime-dir"])
        .arg(dir.join("runtime"))
        .arg("--data-dir")
        .arg(dir)
        .arg("--config-path")
        .arg(config)
        .arg("--cwd")
        .arg(dir)
        .args([
            "--orchestrator-host",
            "--orchestrator-bind-mode",
            "loopback",
            "--orchestrator-port",
        ])
        .arg(orch.to_string());
    ChildGuard(command.spawn().unwrap())
}

fn endpoint_is_up(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    write!(
        stream,
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut status = String::new();
    let _ = BufReader::new(stream).read_line(&mut status);
    status.contains(" 200 ")
}

#[test]
#[ignore = "requires exact CCPANES_TEST_DAEMON_BINARY and CCPANES_TEST_WEB_BINARY paths"]
fn real_companion_outlives_desktop_and_obeys_explicit_stop_and_settings() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = AppPaths::with_config_dir(
        root.join("config"),
        Some(root.to_string_lossy().into_owned()),
    );
    drop(Database::new(root.join("data.db")).unwrap());
    let policy = root.join("config/config.toml");
    let web_port = port();
    let configure = |enabled: bool| {
        write_atomic(&policy, format!("[orchestrator]\nhost='auto'\n[orchestrator.background]\nweb=true\n[webAccess]\nenabled={enabled}\nport={web_port}\nallowDevices=true\n")).unwrap()
    };
    configure(true);
    let mut guard = start_daemon(root, &policy, web_port);
    let client = wait("test daemon", || {
        assert!(guard.0.try_wait().unwrap().is_none());
        let client =
            TerminalDaemonClient::from_manifest_path(root.join("runtime/daemon-manifest.json"))
                .ok()?;
        let status = client.status().ok()?;
        assert_eq!(status.pid, guard.0.id());
        assert!(status.capabilities.iter().any(|s| s == CAPABILITY));
        Some(client)
    });
    let status = || client.web_companion(Operation::Status {}).unwrap().status;
    let initial = wait("background companion", || {
        let state = status();
        (state.running && endpoint_is_up(web_port)).then_some(state)
    });
    assert_eq!(initial.bind_host, "127.0.0.1");
    let settings = WebAccessSettings {
        enabled: true,
        port: web_port,
        allow_devices: true,
        ..Default::default()
    };
    let attach = |ui: &WebAccessLifecycle| ui.attach(&paths, None, &settings, true).unwrap();
    let first = WebAccessLifecycle::default();
    let second = WebAccessLifecycle::default();
    assert_eq!(attach(&first).pid, initial.pid);
    assert_eq!(attach(&second).pid, initial.pid);
    let credential = first.control_endpoint().unwrap();
    assert_eq!(credential.0, web_port);
    first.shutdown_desktop();
    second.shutdown_desktop();
    drop((first, second));
    assert_eq!(status().pid, initial.pid);
    assert!(endpoint_is_up(web_port));
    let next = WebAccessLifecycle::default();
    assert_eq!(attach(&next).pid, initial.pid);
    assert!(!next.stop(&settings).unwrap().running);
    assert!(
        !attach(&next).running,
        "reconnecting must not cancel an explicit stop"
    );
    thread::sleep(Duration::from_secs(3));
    assert!(!status().running);
    assert!(!endpoint_is_up(web_port));
    assert!(next.start(&paths, None, &settings, true).unwrap().running);
    assert!(next.control_endpoint().unwrap().1 != credential.1);
    assert!(next.restart(&paths, None, &settings, true).unwrap().running);
    next.shutdown_desktop();
    configure(false);
    wait("saved disable", || {
        (!status().running && !endpoint_is_up(web_port)).then_some(())
    });
    configure(true);
    wait("saved enable", || endpoint_is_up(web_port).then_some(()));
    client.shutdown().unwrap();
    assert!(wait("daemon shutdown", || guard.0.try_wait().unwrap()).success());
    wait("server release", || {
        (!endpoint_is_up(web_port)).then_some(())
    });
}
