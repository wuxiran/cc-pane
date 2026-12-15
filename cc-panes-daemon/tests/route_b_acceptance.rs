//! S13. Normal runs use Cargo artifacts. An explicit, ignored compatibility test can use an older binary.
//! Exercise the actual process, including the CLI flags and config-file refresh.
use cc_panes_core::{
    repository::{Database, HostPlatform, LeaseRepository},
    services::{DaemonOrchestratorStatus, TerminalDaemonClient, TerminalDaemonManifest},
    utils::{binary_identity::binary_sha256, orchestrator_manifest},
};
use cc_panes_ctl::discovery::{discover_orchestrator_endpoint, IdentityConfidence};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const EXE: &str = env!("CARGO_BIN_EXE_cc-panes-daemon");
const WAIT: Duration = Duration::from_secs(30);

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            // Only our own process handle, including on assertion failure.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(start.elapsed() < WAIT, "timeout waiting for {what}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn isolated_port() -> u16 {
    loop {
        let guard = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = guard.local_addr().unwrap().port();
        if !matches!(port, 47821 | 47822 | 18080) {
            return port;
        }
    }
}

fn launch(dir: &Path, port: u16) -> (ChildGuard, TerminalDaemonClient) {
    launch_binary(dir, Path::new(EXE), Some(port), false)
}

fn launch_binary(
    dir: &Path,
    executable: &Path,
    port: Option<u16>,
    headless_services: bool,
) -> (ChildGuard, TerminalDaemonClient) {
    let runtime = dir.join("runtime");
    let mut command = Command::new(executable);
    command
        .env_clear()
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    for key in ["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    for key in [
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
        command.env(key, dir);
    }
    command
        .env("CCPANES_CONFIG_DIR", dir.join("config"))
        .args(["--host", "127.0.0.1", "--port", "0", "--runtime-dir"])
        .arg(&runtime)
        .arg("--data-dir")
        .arg(dir)
        .arg("--cwd")
        .arg(dir)
        .arg("--config-path")
        .arg(dir.join("config.toml"));
    if headless_services {
        for feature in ["ACP", "AUTOMATIONS", "BOTS", "SHARED_MCP", "HEAVY_JOBS"] {
            command.env(format!("CC_PANES_DAEMON_{feature}"), "1");
        }
    }
    if let Some(port) = port {
        command
            .args([
                "--orchestrator-host",
                "--orchestrator-bind-mode",
                "loopback",
                "--orchestrator-port",
            ])
            .arg(port.to_string());
    }
    let mut child = ChildGuard(command.spawn().expect("launch test daemon"));
    let manifest: TerminalDaemonManifest = wait_for("private manifest", || {
        assert!(child.0.try_wait().unwrap().is_none(), "test daemon stopped");
        serde_json::from_slice(&fs::read(runtime.join("daemon-manifest.json")).ok()?).ok()
    });
    assert_eq!(manifest.pid, child.0.id());
    let addr: SocketAddr = manifest.addr.parse().unwrap();
    assert!(addr.ip().is_loopback() && addr.port() != 0);
    assert!(!manifest.token.is_empty());
    let client = TerminalDaemonClient::new(&manifest.addr, &manifest.token);
    let status = wait_for("authenticated daemon status", || client.status().ok());
    assert_eq!(status.pid, child.0.id());
    assert_eq!(status.started_at, manifest.started_at);
    assert_eq!(status.addr, manifest.addr);
    assert_eq!(status.session_count, 0);
    let sha = binary_sha256(executable).unwrap();
    if port.is_some() || status.binary_sha256.is_some() {
        assert_eq!(status.binary_sha256.as_deref(), Some(sha.as_str()));
    }
    println!("Test daemon pid={} binary_sha256={sha}", child.0.id());
    (child, client)
}

fn expect_host(
    client: &TerminalDaemonClient,
    hosting: bool,
    reason: Option<&str>,
) -> DaemonOrchestratorStatus {
    wait_for(reason.unwrap_or("hosting"), || {
        let state = client.status().ok()?.orchestrator?;
        (state.host == hosting
            && if let Some(reason) = reason {
                state.reason.as_deref() == Some(reason)
            } else {
                state.phase == "hosting"
            })
        .then_some(state)
    })
}

fn shutdown(mut child: ChildGuard, client: TerminalDaemonClient) {
    let status = client.status().unwrap();
    assert_eq!(status.pid, child.0.id());
    assert_eq!(status.session_count, 0);
    client.shutdown().unwrap();
    drop(client);
    assert!(wait_for("graceful process exit", || child.0.try_wait().unwrap()).success());
}

fn sessions_status(port: u16, token: &str) -> u16 {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    write!(stream, "GET /api/sessions HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").unwrap();
    let mut first_line = String::new();
    BufReader::new(stream).read_line(&mut first_line).unwrap();
    first_line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

fn set_mode(dir: &Path, mode: &str) {
    fs::write(
        dir.join("config.toml"),
        format!("[orchestrator]\nhost = \"{mode}\"\n"),
    )
    .unwrap();
}

#[test]
fn isolated_daemon_process_respects_host_eligibility_and_handover() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let port = isolated_port();
    let db_path = dir.join("data.db");
    let manifest = dir.join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE);
    set_mode(dir, "auto");
    if HostPlatform::detect().under_wsl {
        let (child, client) = launch(dir, port);
        let state = expect_host(&client, false, Some("underWsl"));
        assert!(!state.enabled && !state.eligible && state.port.is_none());
        assert!(!manifest.exists() && !db_path.exists());
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
        shutdown(child, client);
        println!("WSL: daemon rejected hosting and did not create data.db");
        return;
    }
    // The fixture stands in for desktop migrations. No existing data is loaded.
    let db = Arc::new(Database::new(db_path).unwrap());
    let repo = LeaseRepository::new(db);
    let lease = || repo.read("orchestration").unwrap().unwrap();
    let (child, client) = launch(dir, port);
    let first = expect_host(&client, true, None);
    assert_eq!(first.port, Some(port));
    assert_eq!(lease().pid, Some(child.0.id().into()));
    assert_eq!(first.lease_epoch, Some(lease().epoch));
    let endpoint = discover_orchestrator_endpoint(dir).unwrap();
    assert_eq!(endpoint.pid, child.0.id());
    assert_eq!(endpoint.identity, IdentityConfidence::Verified);

    // A connected legacy desktop sends no hello. Wait through the real timeout
    // and ensure a second term is acquired only after its disconnect.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (legacy, _) = runtime
        .block_on(tokio_tungstenite::connect_async(
            client.websocket_control_url("desktop"),
        ))
        .expect("test desktop control connection");
    expect_host(&client, false, Some("legacyDesktop"));
    assert!(lease().owner_id.is_none());
    assert!(orchestrator_manifest::read_active_endpoint(dir).is_none());
    drop(legacy);
    let second = expect_host(&client, true, None);
    assert!(second.lease_epoch.unwrap() > first.lease_epoch.unwrap());
    assert_eq!(second.port, first.port);
    assert!(discover_orchestrator_endpoint(dir).unwrap().token == endpoint.token);

    // Exercise the desktop command's production daemon client, not a direct
    // call on the server's rotation implementation.
    assert!(client
        .rotate_host_token(first.lease_epoch.unwrap())
        .is_err());
    assert_eq!(sessions_status(port, &endpoint.token), 200);
    client
        .rotate_host_token(second.lease_epoch.unwrap())
        .unwrap();
    let rotated = discover_orchestrator_endpoint(dir).unwrap();
    assert_eq!(sessions_status(port, &endpoint.token), 401);
    assert_eq!(sessions_status(port, &rotated.token), 200);

    set_mode(dir, "desktop");
    expect_host(&client, false, Some("switchDesktop"));
    assert!(lease().owner_id.is_none());
    assert!(orchestrator_manifest::read_active_endpoint(dir).is_none());
    assert!(TcpListener::bind(("127.0.0.1", port)).is_ok());
    shutdown(child, client);
    println!(
        "Native: verified host, legacy yield, re-election, token rotation and desktop rollback"
    );
}

/// Verify the current discovery/client path against an explicitly supplied,
/// pre-Route-B daemon. Never connect to any pre-existing instance.
#[test]
#[ignore = "requires CC_PANES_TEST_LEGACY_DAEMON pointing to an older build"]
fn current_client_falls_back_with_a_real_legacy_daemon() {
    let binary = std::path::PathBuf::from(
        std::env::var_os("CC_PANES_TEST_LEGACY_DAEMON").expect("path to a legacy daemon"),
    );
    assert!(binary.is_absolute() && binary.is_file());
    let dir = tempfile::tempdir().unwrap();
    set_mode(dir.path(), "auto");
    let (child, client) = launch_binary(dir.path(), &binary, None, false);
    let endpoint = cc_panes_ctl::discovery::discover_daemon_endpoint(dir.path()).unwrap();
    assert_eq!(endpoint.pid, child.0.id());
    let status = client.status().unwrap();
    assert!(!status
        .capabilities
        .iter()
        .any(|cap| cap == "orchestrator_host_v1"));
    assert!(status.orchestrator.is_none());
    assert!(client.orchestrator_snapshot().unwrap().is_none());
    assert!(!dir
        .path()
        .join(orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE)
        .exists());
    shutdown(child, client);
}

fn local_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    bearer: &str,
    body: serde_json::Value,
) -> serde_json::Value {
    use std::io::Read;
    assert!(addr.ip().is_loopback());
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let body = if method == "GET" {
        String::new()
    } else {
        body.to_string()
    };
    write!(stream,"{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, raw) = response.split_once("\r\n\r\n").unwrap();
    assert!(
        head.lines().next().unwrap().contains(" 200 "),
        "{method} {path}: {}",
        head.lines().next().unwrap()
    );
    serde_json::from_str(raw).unwrap()
}

#[test]
fn isolated_headless_services_share_a_single_process_and_one_slot_table() {
    use cc_panes_core::services::{heavy_job_wire, shared_mcp_owner};
    use serde_json::json;
    if HostPlatform::detect().under_wsl {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"),"[orchestrator]\nhost = \"auto\"\n[performance]\nheavyGateEnabled = true\nheavyGateSlots = 1\n").unwrap();
    let _db = Database::new(root.join("data.db")).unwrap();
    let port = isolated_port();
    let (child, client) = launch_binary(root, Path::new(EXE), Some(port), true);
    expect_host(&client, true, None);
    let status = client.status().unwrap();
    for capability in [
        heavy_job_wire::OWNER_CAPABILITY,
        shared_mcp_owner::CAPABILITY,
    ] {
        assert!(
            status.capabilities.iter().any(|c| c == capability),
            "{capability}"
        );
    }
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let (_, token) = orchestrator_manifest::read_active_endpoint(root).unwrap();
    for path in ["/mesh/bots", "/automations"] {
        local_json(address, "GET", path, &token, json!(null));
    }
    let request = |id: &str| json!({"sessionId":id,"cmd":"cargo test"});
    let grant = local_json(
        address,
        "POST",
        "/api/heavy-jobs/acquire",
        &token,
        request("one"),
    );
    assert_eq!(grant["outcome"], "granted");
    let private = |path: &str, body| {
        local_json(
            client.addr().parse().unwrap(),
            "POST",
            &format!("{}/{path}", heavy_job_wire::PRIVATE_PATH),
            client.token(),
            body,
        )
    };
    assert_eq!(private("acquire", request("two"))["outcome"], "queued");
    assert_eq!(
        private("release", json!({"leaseId":grant["leaseId"]}))["released"],
        true
    );
    let second = local_json(
        address,
        "POST",
        "/api/heavy-jobs/acquire",
        &token,
        request("two"),
    );
    assert_eq!(second["outcome"], "granted");
    assert_eq!(
        private("release", json!({"leaseId":second["leaseId"]}))["released"],
        true
    );
    let config = serde_json::from_value(
        json!({"command":"test-not-started","shared":false,"port":isolated_port()}),
    )
    .unwrap();
    client
        .shared_mcp_operation(shared_mcp_owner::Operation::Upsert {
            name: "fixture".into(),
            config,
        })
        .unwrap();
    let reply = client
        .shared_mcp_operation(shared_mcp_owner::Operation::Status)
        .unwrap();
    assert!(reply.servers.contains_key("fixture"));
    client
        .shared_mcp_operation(shared_mcp_owner::Operation::Remove {
            name: "fixture".into(),
        })
        .unwrap();
    shutdown(child, client);
}
