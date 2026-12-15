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

/// One fake daemon exchange: raw request in, JSON body out (None drops it).
type Step = Box<dyn FnOnce(&str) -> Option<String> + Send>;

fn exited_pid() -> u32 {
    let mut child = if cfg!(windows) {
        Command::new("cmd").args(["/C", "exit"]).spawn().unwrap()
    } else {
        Command::new("true").spawn().unwrap()
    };
    child.wait().unwrap();
    child.id()
}

/// A manifest whose address has no listener, written by process `pid`.
fn unreachable_manifest(dir: &Path, pid: u32) -> PathBuf {
    // Bind then drop so nothing listens on the recorded address.
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let path = dir.join("daemon-manifest.json");
    fs::write(
        &path,
        serde_json::json!({"pid":pid,"startedAt":1,"addr":addr,"token":"fixture-only"}).to_string(),
    )
    .unwrap();
    path
}

fn dead_manifest(dir: &Path) -> PathBuf {
    unreachable_manifest(dir, exited_pid())
}

/// Serves one connection per step. Each step sees the raw request and returns
/// a JSON body, or None to drop the connection without replying.
fn fake_daemon(dir: &Path, steps: Vec<Step>) -> (PathBuf, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let path = dir.join("daemon-manifest.json");
    fs::write(
        &path,
        serde_json::json!({"pid":std::process::id(),"startedAt":1,"addr":addr,"token":"fixture-only"})
            .to_string(),
    )
    .unwrap();
    // Never hang the suite when a step is not reached.
    listener.set_nonblocking(true).unwrap();
    let peer = thread::Builder::new().spawn(move || {
        for step in steps {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                    Err(error) => panic!("expected daemon request never arrived: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            std::io::Read::read_exact(&mut reader, &mut body).unwrap();
            request.push_str(&String::from_utf8(body).unwrap());
            if let Some(body) = step(&request) {
                write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body).unwrap();
            }
        }
    })
    .unwrap();
    (path, peer)
}

fn status_with(capability: &'static str) -> Step {
    Box::new(move |request| {
        assert!(request.starts_with("GET /api/daemon/status "), "{request}");
        Some(serde_json::json!({"status":"ok","pid":1,"addr":"127.0.0.1:1","version":"x","startedAt":1,"sessionCount":0,"capabilities":[capability]}).to_string())
    })
}

fn web_reply(op: &'static str, managed: bool) -> Step {
    Box::new(move |request| {
        assert!(
            request.starts_with("POST /api/daemon/web-companion "),
            "{request}"
        );
        assert!(
            request.ends_with(&format!(r#"{{"op":"{op}"}}"#)),
            "{request}"
        );
        let status = WebChild::default().status(&WebAccessSettings::default());
        Some(
            serde_json::to_string(&Reply {
                managed,
                status,
                control: None,
            })
            .unwrap(),
        )
    })
}

#[test]
fn unreachable_live_daemon_is_unknown_ownership_not_local() {
    let temp = tempfile::tempdir().unwrap();
    let web = WebAccessLifecycle {
        link: Mutex::new(Link {
            manifest: Some(unreachable_manifest(temp.path(), std::process::id())),
            ..Default::default()
        }),
        ..Default::default()
    };
    let settings = WebAccessSettings::default();
    assert!(web.status(&settings).is_err());
    assert!(web.stop(&settings).is_err());
    assert!(!web.lock().stopped);
}

#[test]
fn a_lost_attach_reply_keeps_the_daemon_as_presumed_owner() {
    let temp = tempfile::tempdir().unwrap();
    let (path, peer) = fake_daemon(
        temp.path(),
        vec![
            status_with(CAPABILITY),
            web_reply("status", true),
            Box::new(|_| None),
        ],
    );
    let mut link = Link {
        manifest: Some(path),
        ..Default::default()
    };
    assert!(link
        .remote(&WebChild::default(), Operation::Attach {})
        .is_err());
    peer.join().unwrap();
    assert!(link.remote.is_some());
    let web = WebAccessLifecycle {
        link: Mutex::new(link),
        ..Default::default()
    };
    assert!(web.stop(&WebAccessSettings::default()).is_err());
    assert!(!web.lock().stopped);
}

#[test]
fn a_pre_grant_daemon_is_never_delegated_to_and_is_asked_to_stop() {
    let temp = tempfile::tempdir().unwrap();
    let (path, peer) = fake_daemon(
        temp.path(),
        vec![
            status_with(LEGACY_CAPABILITY),
            status_with(LEGACY_CAPABILITY),
            web_reply("stop", true),
        ],
    );
    let mut link = Link {
        manifest: Some(path),
        ..Default::default()
    };
    // Status only looks; activation releases the legacy copy and stays local.
    assert!(link
        .remote(&WebChild::default(), Operation::Status {})
        .unwrap()
        .is_none());
    assert!(link
        .remote(&WebChild::default(), Operation::Attach {})
        .unwrap()
        .is_none());
    peer.join().unwrap();
    assert!(link.remote.is_none());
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
    assert!(matches!(link.client().unwrap(), Daemon::None));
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
