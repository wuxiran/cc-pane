use super::*;
use cc_panes_core::{
    repository::Database,
    utils::{atomic_file::write_atomic, file_lock::FileLock},
};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    sync::Arc,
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
    let held = hold_web_lock(temp.path());
    assert!(link
        .remote(&WebChild::default(), Operation::Attach {})
        .is_err());
    // Once nobody holds the Web lock, the lost owner is gone: host locally.
    drop(held);
    assert!(link
        .remote(&WebChild::default(), Operation::Attach {})
        .unwrap()
        .is_none());
    assert!(link.remote.is_none());
}

/// Stands in for another process (e.g. a daemon) running Web for this dir.
fn hold_web_lock(dir: &Path) -> FileLock {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("web-companion.lock"))
        .unwrap();
    // Parallel tests spawn processes: the lock must end with this guard, not
    // when the last forked copy of the descriptor closes.
    FileLock::try_acquire(file).unwrap()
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
    // A live pid that does not answer: a hung daemon, or a reused pid.
    let web = WebAccessLifecycle {
        link: Mutex::new(Link {
            manifest: Some(unreachable_manifest(temp.path(), std::process::id())),
            ..Default::default()
        }),
        ..Default::default()
    };
    let settings = WebAccessSettings::default();
    let held = hold_web_lock(temp.path());
    assert!(web.status(&settings).is_err());
    assert!(web.stop(&settings).is_err());
    assert!(!web.lock().stopped);
    // Nobody runs Web (e.g. the pid was reused): the desktop can recover.
    drop(held);
    assert!(!web.status(&settings).unwrap().running);
    assert!(web
        .lock()
        .remote(&web.local, Operation::Start {})
        .unwrap()
        .is_none());
}

#[test]
fn a_non_loopback_daemon_is_unknown_ownership_while_web_is_held() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("daemon-manifest.json");
    fs::write(
        &path,
        serde_json::json!({"pid":std::process::id(),"startedAt":1,"addr":"192.0.2.1:9","token":"fixture-only"}).to_string(),
    )
    .unwrap();
    let web = WebAccessLifecycle {
        link: Mutex::new(Link {
            manifest: Some(path),
            ..Default::default()
        }),
        ..Default::default()
    };
    let settings = WebAccessSettings::default();
    // That daemon runs Web, so a local start would fail with WEB_BUSY.
    let held = hold_web_lock(temp.path());
    assert!(web.stop(&settings).is_err());
    assert!(!web.lock().stopped);
    drop(held);
    assert!(!web.stop(&settings).unwrap().running);
    assert!(web.lock().stopped);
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
    let held = hold_web_lock(temp.path());
    assert!(web.stop(&WebAccessSettings::default()).is_err());
    assert!(!web.lock().stopped);
    // The presumed owner died and nobody holds Web any more.
    drop(held);
    assert!(web.stop(&WebAccessSettings::default()).is_ok());
    assert!(web.lock().remote.is_none());
}

#[test]
fn a_failed_legacy_retirement_is_retried_and_reported_until_confirmed() {
    let temp = tempfile::tempdir().unwrap();
    let (path, peer) = fake_daemon(
        temp.path(),
        vec![
            status_with(LEGACY_CAPABILITY),
            Box::new(|_| None),
            status_with(LEGACY_CAPABILITY),
            web_reply("stop", true),
            status_with(LEGACY_CAPABILITY),
        ],
    );
    let mut link = Link {
        manifest: Some(path),
        ..Default::default()
    };
    let local = WebChild::default();
    assert!(link.remote(&local, Operation::Attach {}).is_err());
    // Status retries the retirement instead of silently showing local state.
    assert!(link.remote(&local, Operation::Status {}).unwrap().is_none());
    assert!(link.legacy_retired.is_some());
    // Confirmed: later polls only look.
    assert!(link.remote(&local, Operation::Status {}).unwrap().is_none());
    peer.join().unwrap();
}

#[test]
fn a_pre_grant_daemon_is_never_delegated_to_and_is_asked_to_stop() {
    let temp = tempfile::tempdir().unwrap();
    let (path, peer) = fake_daemon(
        temp.path(),
        vec![
            status_with(LEGACY_CAPABILITY),
            web_reply("stop", true),
            status_with(LEGACY_CAPABILITY),
            web_reply("stop", true),
        ],
    );
    let mut link = Link {
        manifest: Some(path),
        ..Default::default()
    };
    // The first look retires the legacy copy; activation always re-asks, then stays local.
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
    assert!(matches!(
        link.client(&WebChild::default()).unwrap(),
        Daemon::None
    ));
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
    let _held = hold_web_lock(temp.path());
    assert!(web.stop(&WebAccessSettings::default()).is_err());
    assert!(!web.lock().stopped);
}

/// Every test that launches a local child shares one long-lived fake binary,
/// so parallel tests never see the variable change or the file disappear.
#[cfg(unix)]
fn use_fake_web_binary() {
    use std::os::unix::fs::PermissionsExt;
    static FAKE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let fake = FAKE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        let fake = dir.join("fake-web");
        fs::write(&fake, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CCPANES_WEB_BIN", &fake);
        fake
    });
    assert!(fake.exists());
}

/// Answers by path on any number of concurrent connections. Health requests
/// call `on_health` first (it may block); the server stops when dropped.
struct PathDaemon {
    manifest: PathBuf,
    done: Arc<std::sync::atomic::AtomicBool>,
}

impl PathDaemon {
    fn start(dir: &Path, on_health: impl Fn() + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let manifest = dir.join("daemon-manifest.json");
        fs::write(
            &manifest,
            serde_json::json!({"pid":std::process::id(),"startedAt":1,"addr":addr,"token":"fixture-only"})
                .to_string(),
        )
        .unwrap();
        listener.set_nonblocking(true).unwrap();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = done.clone();
        let on_health = Arc::new(on_health);
        thread::Builder::new()
            .spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Acquire) {
                    let Ok((stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    };
                    let on_health = on_health.clone();
                    thread::Builder::new()
                        .spawn(move || serve_by_path(stream, &*on_health))
                        .unwrap();
                }
            })
            .unwrap();
        Self { manifest, done }
    }
}

impl Drop for PathDaemon {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Release);
    }
}

fn serve_by_path(mut stream: TcpStream, on_health: &dyn Fn()) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    std::io::Read::read_exact(&mut reader, &mut body).unwrap();
    let body = if head.starts_with("GET /api/health ") {
        on_health();
        r#"{"status":"ok"}"#.to_owned()
    } else if head.starts_with("GET /api/daemon/status ") {
        serde_json::json!({"status":"ok","pid":1,"addr":"127.0.0.1:1","version":"x","startedAt":1,"sessionCount":0,"capabilities":[CAPABILITY]}).to_string()
    } else {
        // Grant-aware, but declines Web: the desktop stays the host.
        let status = WebChild::default().status(&WebAccessSettings::default());
        serde_json::to_string(&Reply {
            managed: false,
            status,
            control: None,
        })
        .unwrap()
    };
    let _ = write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",body.len(),body);
}

/// A Stop that arrives while a daemon replacement restarts the local child
/// must not succeed and then be undone by that restart.
#[cfg(unix)]
#[test]
fn a_stop_during_the_replacement_restart_is_not_undone() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = Arc::new(AppPaths::with_config_dir(
        root.join("config"),
        Some(root.to_string_lossy().into_owned()),
    ));
    let runtime = paths.runtime_dir();
    fs::create_dir_all(&runtime).unwrap();
    use_fake_web_binary();
    let settings = WebAccessSettings {
        port: port(),
        ..Default::default()
    };
    let web = Arc::new(WebAccessLifecycle::default());
    // Launch against a first daemon, so the replacement must restart the child.
    let first = PathDaemon::start(&runtime, || {});
    assert!(web.attach(&paths, None, &settings, true).unwrap().running);
    drop(first);
    // The replacement holds the restart's health probe until released.
    let (entered, in_restart) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    let entered = Mutex::new(entered);
    let second = PathDaemon::start(&runtime, move || {
        let _ = entered.lock().unwrap().send(());
        let _ = released
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5));
    });
    let addr = TerminalDaemonClient::from_manifest_path(&second.manifest)
        .unwrap()
        .addr()
        .to_owned();
    let replacing = {
        let (web, paths, settings) = (web.clone(), paths.clone(), settings.clone());
        thread::Builder::new()
            .spawn(move || web.restart_if_daemon_changed(&paths, None, &settings, true, &addr))
            .unwrap()
    };
    in_restart.recv_timeout(Duration::from_secs(10)).unwrap();
    let (stopped_tx, stopped) = std::sync::mpsc::channel();
    let stopping = {
        let (web, settings) = (web.clone(), settings.clone());
        thread::Builder::new()
            .spawn(move || {
                let result = web.stop(&settings).map(|s| s.running);
                let _ = stopped_tx.send(());
                result
            })
            .unwrap()
    };
    // Give an unserialized Stop every chance to finish inside the window.
    let raced = stopped.recv_timeout(Duration::from_secs(1)).is_ok();
    release.send(()).unwrap();
    assert!(replacing.join().unwrap().unwrap());
    assert_eq!(stopping.join().unwrap().ok(), Some(false));
    let running = web.local.status(&settings).running;
    web.shutdown_desktop();
    assert!(
        !running,
        "Web came back after a successful stop (raced: {raced})"
    );
}

/// A replacement daemon that declines Web ownership must not leave the local
/// child talking to the retired daemon.
#[cfg(unix)]
#[test]
fn a_declining_replacement_daemon_restarts_the_local_child() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = AppPaths::with_config_dir(
        root.join("config"),
        Some(root.to_string_lossy().into_owned()),
    );
    let runtime = paths.runtime_dir();
    fs::create_dir_all(&runtime).unwrap();
    use_fake_web_binary();
    let health: Step = Box::new(|r| {
        assert!(r.starts_with("GET /api/health "), "{r}");
        Some(r#"{"status":"ok"}"#.into())
    });
    // Old daemon: no Web capability; the local child is launched against it.
    let (_, old) = fake_daemon(
        &runtime,
        vec![status_with("none"), health, status_with("none")],
    );
    let settings = WebAccessSettings {
        port: port(),
        ..Default::default()
    };
    let web = WebAccessLifecycle::default();
    let first = web.attach(&paths, None, &settings, true).unwrap();
    old.join().unwrap();
    assert!(first.running);
    // Replacement: grant-aware but declines (no background.web grant).
    let health: Step = Box::new(|r| {
        assert!(r.starts_with("GET /api/health "), "{r}");
        Some(r#"{"status":"ok"}"#.into())
    });
    let (path, new) = fake_daemon(
        &runtime,
        vec![
            status_with(CAPABILITY),
            status_with(CAPABILITY),
            web_reply("status", false),
            health,
            status_with(CAPABILITY),
        ],
    );
    let addr = TerminalDaemonClient::from_manifest_path(&path)
        .unwrap()
        .addr()
        .to_owned();
    assert!(web
        .restart_if_daemon_changed(&paths, None, &settings, true, &addr)
        .unwrap());
    new.join().unwrap();
    let second = web.status(&settings);
    web.shutdown_desktop();
    assert_ne!(first.pid, None);
    assert_ne!(second.map(|s| s.pid).ok().flatten(), first.pid);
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
