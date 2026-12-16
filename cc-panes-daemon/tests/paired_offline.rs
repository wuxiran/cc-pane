//! Run with node scripts/accept-route-b.mjs --paired-only. These are real loopback
//! protocols. Physical Windows and two-machine checks are separate.
use cc_panes_api::control::{
    capabilities::*, ControlDownlink, ControlUplink, OrchestratorSnapshot, UiProviderHello,
    CONTROL_PROTOCOL_VERSION, ORCHESTRATOR_PROTOCOL_VERSION,
};
use cc_panes_core::{
    models::{
        settings::CliLauncherOverride,
        workflow::{WorkflowStageStatus, WorkflowStatus, WorkflowTaskStatus},
        DeviceAddRequest, DeviceConnection,
    },
    repository::{Database, HostPlatform, ProjectRepository, WorkflowRepository},
    services::{
        remote_terminal::RemoteSessionRouter, DeviceService, DeviceTokenService,
        MemoryDeviceTokenStore, ProjectService, SettingsService, SshConnectionService,
        SshCredentialService, SshMachineService, TerminalBackend, TerminalDaemonClient,
        TerminalDaemonManifest, WorkspaceService,
    },
    utils::orchestrator_manifest::read_active_endpoint,
};
use cc_panes_orchestrator::notification::HOST_NOTICE;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};

const WAIT: Duration = Duration::from_secs(30);
const WORKSPACE: &str = "paired-fixture";

fn wait<T>(name: &str, mut next: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = next() {
            return v;
        }
        assert!(start.elapsed() < WAIT, "timeout waiting for {name}");
        thread::sleep(Duration::from_millis(80));
    }
}

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn reserve() -> TcpListener {
    loop {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        if !matches!(
            listener.local_addr().unwrap().port(),
            47821 | 47822 | 14200 | 18080
        ) {
            return listener;
        }
    }
}

// Run the fixture as a native PTY child on both Windows and Unix. Avoid
// shell startup files, .cmd quoting, and CLI-specific profile migrations.
#[test]
#[ignore = "interactive child of the isolated paired Web test"]
fn fixture_echo() {
    use std::io::BufRead;
    assert_eq!(std::env::var("CCPANES_FIXTURE_ECHO").as_deref(), Ok("1"));
    println!("MOCK-READY");
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        match line.unwrap().trim() {
            "EXIT-FIXTURE" => std::process::exit(7),
            "PING" => println!("MOCK-RECEIVED"),
            _ => continue,
        }
        std::io::stdout().flush().unwrap();
    }
}

fn launch(
    root: &Path,
    project: &Path,
    webhook: &TcpListener,
) -> (Guard, TerminalDaemonClient, u16, u16) {
    let web = std::env::var_os("CCPANES_TEST_WEB_BINARY").expect("run the acceptance script");
    assert!(Path::new(&web).is_absolute() && Path::new(&web).is_file());
    let (host, web_guard) = (reserve(), reserve());
    let port = host.local_addr().unwrap().port();
    let web_port = web_guard.local_addr().unwrap().port();
    let settings = SettingsService::new_with_config_path(root.join("config.toml"));
    let mut cfg = settings.get_settings();
    assert!(!cfg.web_access.allow_devices && !cfg.web_access.allow_remote_force_adopt);
    assert!(!cfg.im.enabled);
    cfg.im.enabled = true;
    cfg.orchestrator.background.im = true;
    // Headless Web needs its own explicit grant (enabled=true alone is the default).
    cfg.orchestrator.background.web = true;
    cfg.im.channels.push(
        serde_json::from_value(json!({
            "id":"isolated", "name":"mock", "channelType":"webhook", "enabled":true,
            "url":format!("http://{}/exit", webhook.local_addr().unwrap()),
            "events":["session_exited"]
        }))
        .unwrap(),
    );
    cfg.orchestrator.host = "auto".into();
    cfg.orchestrator.bind_mode = "loopback".into();
    cfg.terminal.daemon_enabled = true;
    cfg.web_access.enabled = true;
    cfg.web_access.allow_devices = true;
    cfg.web_access.allow_lan = false;
    cfg.web_access.port = web_port;
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let fixture = std::env::current_exe().unwrap();
    for tool in ["fx", "codex"] {
        cfg.cli_launchers.overrides.insert(
            tool.into(),
            CliLauncherOverride {
                command: fixture.to_str().unwrap().to_owned(),
            },
        );
    }
    settings.replace_settings_verbatim(cfg).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_cc-panes-daemon"));
    command
        .env_clear()
        .current_dir(root)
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
        command.env(key, root);
    }
    #[cfg(unix)]
    command
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("SHELL", "/bin/sh");
    #[cfg(windows)]
    command.env(
        "PATH",
        std::env::join_paths([
            bin,
            std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32"),
        ])
        .unwrap(),
    );
    let runtime = root.join("runtime");
    command
        .env("CCPANES_WEB_BIN", web)
        .env("CCPANES_WEB_LOOPBACK_ONLY", "1")
        .env("CCPANES_CONFIG_DIR", root.join("config"))
        .env("CODEX_HOME", root.join(".codex"))
        .args(["--host", "127.0.0.1", "--port", "0", "--runtime-dir"])
        .arg(&runtime)
        .arg("--data-dir")
        .arg(root)
        .arg("--cwd")
        .arg(project)
        .arg("--config-path")
        .arg(settings.config_path())
        .args([
            "--orchestrator-host",
            "--orchestrator-bind-mode",
            "loopback",
            "--orchestrator-port",
        ])
        .arg(port.to_string());
    drop((host, web_guard));
    let mut guard = Guard(command.spawn().unwrap());
    let manifest: TerminalDaemonManifest = wait("private manifest", || {
        assert!(guard.0.try_wait().unwrap().is_none());
        serde_json::from_slice(&fs::read(runtime.join("daemon-manifest.json")).ok()?).ok()
    });
    assert_eq!(manifest.pid, guard.0.id());
    assert!(manifest.addr.starts_with("127.0.0.1:") && !manifest.token.is_empty());
    let client = TerminalDaemonClient::new(&manifest.addr, &manifest.token);
    wait("orchestrator hosting", || {
        let status = client.status().ok()?;
        assert_eq!(guard.0.id(), status.pid);
        let state = status.orchestrator?;
        (state.host && state.port == Some(port)).then_some(())
    });
    (guard, client, port, web_port)
}

fn web_pid(client: &TerminalDaemonClient, web_port: u16) -> u32 {
    wait("loopback companion", || {
        let reply = client
            .web_companion(serde_json::from_value(json!({"op":"status"})).unwrap())
            .ok()?;
        if !reply.managed || !reply.status.running {
            return None;
        }
        assert_eq!(reply.status.bind_host, "127.0.0.1");
        assert_eq!(reply.status.port, web_port);
        reply.status.pid
    })
}

struct Endpoint<'a>(u16, &'a str);
impl Endpoint<'_> {
    fn request(&self, path: &str, body: Option<Value>, headers: &str) -> (u16, String, String) {
        let method = if body.is_some() { "POST" } else { "GET" };
        let body = body.map(|v| v.to_string()).unwrap_or_default();
        let mut stream = TcpStream::connect(("127.0.0.1", self.0)).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        write!(stream,"{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",self.1,body.len()).unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
        let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, headers.to_string(), body.to_string())
    }

    fn json(&self, path: &str, body: Option<Value>) -> Value {
        let (status, _, text) = self.request(path, body, "");
        assert!((200..300).contains(&status), "{path} returned {status}");
        if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap()
        }
    }

    fn create_approval(&self, project: &Path) -> String {
        let accept = "Accept: application/json, text/event-stream\r\n";
        let (status,headers,_) = self.request("/mcp", Some(json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"paired-test","version":"0"}}
        })),accept);
        assert_eq!(status, 200);
        let session = headers
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("mcp-session-id"))
            .unwrap()
            .1
            .trim();
        let headers = format!("{accept}mcp-session-id: {session}\r\n");
        let (status, _, _) = self.request(
            "/mcp",
            Some(json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
            &headers,
        );
        assert!((200..300).contains(&status));
        let (status,_,body) = self.request("/mcp",Some(json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_workflow",
                "arguments":{"projectPath":project,"stages":[{"key":"approval","requiresApproval":true,
                  "tasks":[{"key":"job","prompt":"never dispatched","cliTool":"codex"}]}]}}
        })),&headers);
        assert_eq!(status, 200);
        let result = body
            .lines()
            .filter_map(|line| {
                serde_json::from_str::<Value>(line.strip_prefix("data:").unwrap_or(line).trim())
                    .ok()
            })
            .find(|v| v["id"] == 2)
            .unwrap();
        assert_ne!(result["result"]["isError"], true);
        let created: Value =
            serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        created["workflowId"].as_str().unwrap().to_owned()
    }
}

type Desktop = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
async fn frame(ws: &mut Desktop) -> ControlDownlink {
    loop {
        if let Message::Text(msg) = ws.next().await.unwrap().unwrap() {
            if let Some(frame) = ControlDownlink::parse(&msg).unwrap() {
                return frame;
            }
        }
    }
}

async fn desktop(client: &TerminalDaemonClient) -> Desktop {
    tokio::time::timeout(WAIT, async {
        let (mut ws, _) = connect_async(client.websocket_control_url("desktop"))
            .await
            .unwrap();
        let hello = ControlUplink::UiProviderHello(UiProviderHello {
            protocol: CONTROL_PROTOCOL_VERSION,
            instance_id: client.instance_id().to_owned(),
            capabilities: [
                UI_PROVIDER_V1,
                ORCHESTRATOR_EVENT_V1,
                UI_CALL_HANDSHAKE_V1,
                HOST_COORDINATION_V1,
                WORKFLOW_LEASE_V1,
                AUTOMATION_HOST_V1,
                TASK_QUEUE_HOST_V1,
                UI_TOOL_FORWARD_V1,
                HOST_EVENTS_V1,
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            orchestrator_protocol: ORCHESTRATOR_PROTOCOL_VERSION,
            app_version: "fixture".into(),
            bridge_endpoint: None,
        });
        ws.send(Message::Text(hello.to_json().into()))
            .await
            .unwrap();
        // Broadcasts and directed replies use separate queues. Host changes
        // can arrive first, but no directed call or digest may precede welcome.
        loop {
            match frame(&mut ws).await {
                ControlDownlink::UiProviderWelcome(welcome) => {
                    assert!(welcome.accepted && welcome.primary);
                    break;
                }
                ControlDownlink::OrchestratorEvent(event) if event.event != HOST_NOTICE => {}
                _ => panic!("received a directed message before provider welcome"),
            }
        }
        assert_eq!(client.status().unwrap().desktop_client_count, Some(1));
        ws
    })
    .await
    .unwrap()
}

async fn notice(ws: &mut Desktop) -> Value {
    loop {
        if let ControlDownlink::OrchestratorEvent(event) = frame(ws).await {
            if event.event == HOST_NOTICE {
                return event.payload;
            }
        }
    }
}

fn disconnected(client: &TerminalDaemonClient, ws: Desktop) {
    drop(ws);
    wait("desktop disconnect", || {
        (client.status().ok()?.desktop_client_count == Some(0)).then_some(())
    });
}

fn snapshot(client: &TerminalDaemonClient) -> OrchestratorSnapshot {
    serde_json::from_value(client.orchestrator_snapshot().unwrap().unwrap()).unwrap()
}

// Use the same device adapter as the Mac UI with an in-memory token store.
// No credentials, tunnels or device records from the user's machine.
fn paired_client(dir: &Path, port: u16, token: &str) -> (RemoteSessionRouter, String) {
    let credentials = Arc::new(SshCredentialService::new_memory());
    let devices = Arc::new(DeviceService::new(
        dir.join("devices.json"),
        Arc::new(MemoryDeviceTokenStore::default()),
        Arc::new(SshMachineService::new(
            dir.join("ssh.json"),
            credentials.clone(),
        )),
        Arc::new(SshConnectionService::new(
            credentials,
            dir.join("known-hosts"),
        )),
    ));
    let device = devices
        .add(DeviceAddRequest {
            name: "fixture host".into(),
            connection: DeviceConnection::Direct {
                base_url: format!("http://127.0.0.1:{port}"),
            },
            token: Some(token.to_owned()),
        })
        .unwrap();
    (
        RemoteSessionRouter::new(
            dir.join("routes.json"),
            Arc::new(cc_panes_core::services::DeviceDirectory::follower(devices)),
        ),
        device.id,
    )
}

fn receive_exit(listener: &TcpListener) -> String {
    use std::io::{BufRead, BufReader};
    let mut stream = wait("offline IM webhook", || listener.accept().ok()).0;
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut headers = reader.by_ref().lines().map(Result::unwrap);
    assert!(headers.next().unwrap().starts_with("POST /exit "));
    let len = headers
        .take_while(|v| !v.is_empty())
        .filter_map(|h| {
            h.to_ascii_lowercase()
                .strip_prefix("content-length:")?
                .trim()
                .parse::<usize>()
                .ok()
        })
        .last()
        .unwrap();
    assert!(len < 65536);
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    stream
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
        .unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload["kind"], "session_exited");
    payload["sessionId"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run node scripts/accept-route-b.mjs --paired-only with the companion binary"]
async fn paired_web_without_desktop() {
    assert!(!HostPlatform::detect().under_wsl, "WSL is a non-host");
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let project = root.join("fixture");
    fs::create_dir(&project).unwrap();
    let db = Arc::new(Database::new(root.join("data.db")).unwrap());
    let workflows = WorkflowRepository::new(db.clone());
    ProjectService::new(Arc::new(ProjectRepository::new(db)))
        .add_project(project.to_str().unwrap())
        .unwrap();
    WorkspaceService::new(root.join("workspaces"))
        .create_workspace(WORKSPACE, None)
        .unwrap();
    let tokens = DeviceTokenService::in_data_dir(root);
    let webhook = reserve();
    webhook.set_nonblocking(true).unwrap();
    let (mut guard, client, port, web_port) = launch(root, &project, &webhook);
    let pid = web_pid(&client, web_port);
    wait("listening companion socket", || {
        TcpStream::connect(("127.0.0.1", web_port)).ok()
    });
    let ws = desktop(&client).await;
    let (code, _) = tokens.create_pairing_code().unwrap();
    let pair = json!({"code":code,"name":"fixture Mac"});
    let endpoint = Endpoint(web_port, "");
    let paired = endpoint.json("/api/device/pair", Some(pair.clone()));
    assert_eq!(endpoint.request("/api/device/pair", Some(pair), "").0, 401);
    let mac = Endpoint(web_port, paired["token"].as_str().unwrap());
    assert!(!mac.1.is_empty());
    assert_eq!(paired["instanceId"], tokens.instance_id().unwrap());
    let launch = json!({"projectPath":project,"cols":90,"rows":25,"workspaceName":WORKSPACE,
        "cliTool":"fx","providerSelection":"none","skipMcp":true,
        "extraEnv":{"CCPANES_FIXTURE_ECHO":"1"},
        "adapterOptions":{"extraArgs":["--ignored","--exact","fixture_echo","--nocapture","--color=never"]}});
    let old = client
        .create_session(serde_json::from_value(launch.clone()).unwrap())
        .unwrap();
    assert!(client.claim_session(&old, None).unwrap());
    disconnected(&client, ws);
    assert_eq!(web_pid(&client, web_port), pid);
    let peer = tempfile::tempdir().unwrap();
    let (router, device) = paired_client(peer.path(), web_port, mac.1);
    let backend = router.device_backend(&device);
    assert!(mac.json("/api/device/info", None).is_object());
    let workspaces = mac.json("/api/workspaces", None);
    assert!(workspaces
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["name"] == WORKSPACE));
    assert!(mac
        .json("/api/sessions", None)
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["sessionId"] == old));
    assert!(backend.get_session_status(&old).unwrap().is_some());
    let adopt = || match router.attach_session(&old, &device) {
        Ok(()) => true,
        Err(err) if err.code() == Some("SESSION_CLAIMED") => false,
        Err(err) => panic!("device attach failed: {err}"),
    };
    assert!(!adopt(), "must respect the outstanding desktop lease");
    assert!(router.device_of(&old).is_none());
    assert_eq!(
        client.list_session_claims().unwrap()[&old],
        client.instance_id()
    );
    // A crashed desktop cannot cooperate. Let its default 30 s claim lapse
    // without renewing or releasing it, then adopt through the paired Web API.
    let started = Instant::now();
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if adopt() {
                break;
            }
        }
    })
    .await
    .expect("ordinary adoption after desktop lease expiry");
    println!("Ordinary adoption succeeded after {:?}", started.elapsed());
    let remote = backend
        .create_session(serde_json::from_value(launch).unwrap())
        .unwrap();
    assert_eq!(router.device_of(&old).as_ref(), Some(&device));
    router.register(&remote, &device);
    assert_ne!(old, remote);
    let claims = client.list_session_claims().unwrap();
    assert_ne!(claims[&old], client.instance_id());
    assert_eq!(claims[&old], claims[&remote]);
    for sid in [&old, &remote] {
        let output = || {
            mac.json(&format!("/api/sessions/{sid}/output?lines=50"), None)
                .to_string()
        };
        wait("mock CLI", || output().contains("MOCK-READY").then_some(()));
        let url = backend.event_stream_url(sid).expect("device stream");
        let (mut output_ws, _) = connect_async(url).await.expect("paired WS handshake");
        // The Web-to-daemon subscription may still be opening when the first
        // client handshake completes. Only repeat the fixture's inert ping.
        tokio::time::timeout(WAIT, async {
            let mut data = String::new();
            let mut ping = tokio::time::interval(Duration::from_millis(500));
            loop {
                tokio::select! {
                    _ = ping.tick() => backend.write(sid, "PING\r").unwrap(),
                    message = output_ws.next() => {
                        let msg = message.expect("open device stream").expect("stream frame");
                        if let Message::Text(text) = msg {
                            let event: Value = serde_json::from_str(&text).unwrap();
                            if event["type"] == "output" {
                                data.push_str(event["data"].as_str().unwrap());
                                if data.contains("MOCK-RECEIVED") {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        })
        .await
        .expect("live terminal output on paired WS");
        output_ws.close(None).await.unwrap();
        assert!(backend
            .get_session_recovery_snapshot(sid)
            .unwrap()
            .is_some());
        wait("paired PTY echo", || {
            output().contains("MOCK-RECEIVED").then_some(())
        });
    }
    println!("Paired before disconnect, found workspace, respected prior lease, wrote both PTYs");
    let (host_port, token) = read_active_endpoint(root).unwrap();
    assert_eq!(host_port, port);
    let workflow_id = Endpoint(port, &token).create_approval(&project);
    let approval = format!("workflow_approval:{workflow_id}:0");
    let assert_still_waiting = || {
        let workflow = workflows
            .get(&workflow_id)
            .unwrap()
            .expect("workflow retained");
        assert_eq!(workflow.status, WorkflowStatus::WaitingApproval);
        let stage = workflow.stage_by_key("approval").unwrap();
        assert_eq!(stage.status, WorkflowStageStatus::WaitingApproval);
        assert!(stage.approved_at.is_none() && stage.approved_via.is_none());
        assert_eq!(stage.tasks.len(), 1);
        assert_eq!(stage.tasks[0].status, WorkflowTaskStatus::Pending);
        assert!(stage.tasks[0].binding_id.is_none());
    };
    wait("real workflow approval", || {
        snapshot(&client)
            .pending_notifications
            .iter()
            .any(|n| n.dedupe_key == approval)
            .then_some(())
    });
    assert_still_waiting();
    for sid in [&old, &remote] {
        mac.json(
            &format!("/api/sessions/{sid}/write"),
            Some(json!({"data":"EXIT-FIXTURE\r"})),
        );
    }
    let pending = wait("two PTY exits", || {
        let items = snapshot(&client).pending_notifications;
        [&old, &remote]
            .iter()
            .all(|id| items.iter().any(|n| n.dedupe_key == format!("exit:{id}")))
            .then_some(items)
    });
    assert_eq!(
        pending.iter().filter(|n| n.dedupe_key == approval).count(),
        1
    );
    assert!(pending.iter().all(|n| n.count == 1 && n.body.is_none()));
    assert_eq!(client.status().unwrap().desktop_client_count, Some(0));
    let mut sent = [receive_exit(&webhook), receive_exit(&webhook)];
    let mut expected = [old.clone(), remote.clone()];
    sent.sort();
    expected.sort();
    assert_eq!(sent, expected);
    println!("Local IM webhook received one exit for each PTY");
    let mut ws = desktop(&client).await;
    let digest = tokio::time::timeout(WAIT, notice(&mut ws)).await.unwrap();
    assert_eq!(
        digest,
        json!({"type":"digest","count":pending.len(),"latest":"Workflow approval needed"})
    );
    wait("written digest", || {
        snapshot(&client)
            .pending_notifications
            .is_empty()
            .then_some(())
    });
    assert_still_waiting();
    disconnected(&client, ws);
    let mut ws = desktop(&client).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(600), notice(&mut ws))
            .await
            .is_err()
    );
    disconnected(&client, ws);
    assert_eq!(web_pid(&client, web_port), pid);
    assert_still_waiting();
    println!(
        "Workflow persisted as waiting without a task binding before and after both reconnects"
    );
    // The paired grant does not itself give approval rights. The CLI
    // session credential also remains insufficient at the internal endpoint.
    const LIST: &str = "/api/workflow-approvals";
    const APPROVE: &str = "/api/workflow-approvals/approve";
    assert_eq!(mac.request(LIST, None, "").0, 403);
    assert_eq!(Endpoint(port, &token).request(LIST, None, "").0, 401);
    let local = SettingsService::new_with_config_path(root.join("config.toml"));
    let allow = |enabled| {
        let mut settings = local.get_settings();
        settings.orchestrator.background.remote_approval = enabled;
        local.replace_settings_verbatim(settings).unwrap();
    };
    allow(true);
    let pending = mac.json(LIST, None);
    let entry = pending["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["workflowId"] == workflow_id)
        .expect("paired pending workflow");
    assert_eq!(entry["taskCount"], 1);
    assert!(!pending.to_string().contains("never dispatched"));
    let mut decision = json!({});
    for field in [
        "workflowId",
        "stageKey",
        "stageIndex",
        "workflowUpdatedAt",
        "approvalId",
    ] {
        decision[field] = entry[field].clone();
    }
    let mut stale = decision.clone();
    stale["stageKey"] = json!("wrong-stage");
    assert_eq!(mac.request(APPROVE, Some(stale), "").0, 409);
    allow(false);
    assert_eq!(mac.request(APPROVE, Some(decision.clone()), "").0, 403);
    assert_still_waiting();
    allow(true);
    let accepted = mac.json(APPROVE, Some(decision.clone()));
    assert_eq!(accepted["approved"], true);
    assert_eq!(accepted["changed"], true);
    let again = mac.json(APPROVE, Some(decision.clone()));
    assert_eq!(again["changed"], false);
    let approved = workflows.get(&workflow_id).unwrap().unwrap();
    assert!(approved.stages[0]
        .approved_via
        .as_deref()
        .unwrap()
        .starts_with("device:"));
    assert!(mac.json(LIST, None)["approvals"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(tokens.revoke("fixture Mac").unwrap(), 1);
    assert_eq!(mac.request(APPROVE, Some(decision), "").0, 401);
    println!("An explicit paired decision approved one stage exactly once; stale, disabled and revoked decisions were refused");
    assert_eq!(mac.request("/api/workspaces", None, "").0, 401);
    assert!(backend.get_session_status(&old).is_err());
    assert_eq!(mac.request("/api/sessions", Some(json!({})), "").0, 401);
    for session in client.list_sessions().unwrap() {
        client.kill_session(&session.session_id).unwrap();
    }
    client.shutdown().unwrap();
    assert!(wait("clean shutdown", || guard.0.try_wait().unwrap()).success());
    println!(
        "Workflow approval + real PTY exits delivered once, revoked device rejected on {}",
        std::env::consts::OS
    );
}
