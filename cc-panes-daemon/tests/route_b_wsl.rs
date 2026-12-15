//! Real WSL only. Run via node scripts/accept-route-b-wsl.mjs.
#![cfg(target_os = "linux")]

use cc_panes_core::{
    repository::HostPlatform,
    services::{
        heavy_job_wire, shared_mcp_owner, web_companion, DaemonOrchestratorStatus,
        TerminalDaemonClient, TerminalDaemonManifest, DAEMON_CAPABILITY_ORCHESTRATOR_HOST,
    },
    utils::{binary_identity::binary_sha256, orchestrator_manifest::ORCHESTRATOR_MANIFEST_FILE},
};
use std::{
    fs,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const DAEMON: &str = env!("CARGO_BIN_EXE_cc-panes-daemon");

struct OwnedDaemon(Child);

impl Drop for OwnedDaemon {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn wait<T>(name: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = probe() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(45), "timeout: {name}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn launch(dir: &Path, port: u16) -> OwnedDaemon {
    let config = dir.join("config.toml");
    fs::write(&config, "[orchestrator]\nhost = \"auto\"\n").unwrap();
    let mut cmd = Command::new(DAEMON);
    cmd.env_clear()
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_DATA_HOME", dir)
        .env("XDG_CACHE_HOME", dir)
        .env("CCPANES_CONFIG_DIR", dir.join("config"))
        .args(["--host", "127.0.0.1", "--port", "0", "--cwd"])
        .arg(dir)
        .arg("--runtime-dir")
        .arg(dir.join("runtime"))
        .arg("--config-path")
        .arg(config)
        // Explicit data dir avoids Windows profile discovery under WSL.
        .arg("--data-dir")
        .arg(dir)
        .args([
            "--orchestrator-host",
            "--orchestrator-bind-mode",
            "loopback",
            "--orchestrator-port",
        ])
        .arg(port.to_string());
    for key in [
        "CC_PANES_DAEMON_ACP",
        "CC_PANES_DAEMON_AUTOMATIONS",
        "CC_PANES_DAEMON_BOTS",
        "CC_PANES_DAEMON_IM",
        "CC_PANES_DAEMON_SHARED_MCP",
        "CC_PANES_DAEMON_HEAVY_JOBS",
        "CC_PANES_DAEMON_MESH_DISCOVERY",
        "CC_PANES_DAEMON_PREPARED_ENGINES",
    ] {
        cmd.env(key, "1");
    }
    OwnedDaemon(cmd.spawn().expect("start isolated WSL daemon"))
}

fn assert_no_host_files(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        assert!(
            name != ORCHESTRATOR_MANIFEST_FILE
                && name != "data.db"
                && !name.starts_with("data.db-"),
            "unexpected host artifact: {name}"
        );
        if entry.file_type().unwrap().is_dir() {
            assert_no_host_files(&entry.path());
        }
    }
}

fn orchestration_addr() -> SocketAddr {
    // Release before launch so an occupied socket cannot mask a host attempt.
    loop {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = socket.local_addr().unwrap();
        if !matches!(addr.port(), 47821 | 47822 | 14200 | 18080) {
            return addr;
        }
    }
}

#[test]
#[ignore = "requires WSL; use node scripts/accept-route-b-wsl.mjs"]
fn wsl_rejects_hosting_with_all_services_requested() {
    let platform = HostPlatform::detect();
    assert!(platform.under_wsl, "real WSL required");
    let base = std::env::temp_dir().canonicalize().unwrap();
    assert!(!platform.is_on_drvfs(&base), "refusing Windows storage");
    let home = tempfile::tempdir_in(base).unwrap();
    let dir = home.path();
    let addr = orchestration_addr();
    let mut child = launch(dir, addr.port());
    let manifest: TerminalDaemonManifest = wait("private daemon manifest", || {
        assert!(child.0.try_wait().unwrap().is_none());
        let bytes = fs::read(dir.join("runtime/daemon-manifest.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    });
    assert_eq!(manifest.pid, child.0.id());
    let endpoint: SocketAddr = manifest.addr.parse().unwrap();
    assert!(endpoint.ip() == Ipv4Addr::LOCALHOST && endpoint.port() != 0);
    assert!(!manifest.token.is_empty());
    assert_ne!(
        addr, endpoint,
        "daemon reused the requested orchestration port"
    );
    let client = TerminalDaemonClient::new(&manifest.addr, &manifest.token);
    let sha = binary_sha256(Path::new(DAEMON)).unwrap();
    let status = wait("private daemon status", || client.status().ok());
    assert_eq!(status.pid, child.0.id());
    assert_eq!(status.started_at, manifest.started_at);
    assert_eq!(status.addr, manifest.addr);
    assert_eq!(status.binary_sha256.as_deref(), Some(sha.as_str()));
    assert_eq!(status.session_count, 0);
    assert_eq!(status.desktop_client_count, Some(0));
    assert_eq!(
        status.orchestrator,
        Some(DaemonOrchestratorStatus::disabled("underWsl"))
    );
    let has = |cap: &str| status.capabilities.iter().any(|name| name == cap);
    assert!(has(DAEMON_CAPABILITY_ORCHESTRATOR_HOST));
    assert!(!has(web_companion::CAPABILITY));
    assert!(!has(web_companion::LEGACY_CAPABILITY));
    assert!(!has(shared_mcp_owner::CAPABILITY));
    assert!(!has(heavy_job_wire::OWNER_CAPABILITY));
    assert_no_host_files(dir);
    drop(TcpListener::bind(addr).expect("orchestration port should be free"));
    client.shutdown().unwrap();
    assert!(wait("daemon shutdown", || child.0.try_wait().unwrap()).success());
    assert_no_host_files(dir);
    println!(
        "WSL non-host verified: underWsl pid={} binary_sha256={sha}",
        status.pid
    );
}
