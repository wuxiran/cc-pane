//! HTTP entry points with no desktop, no device credentials and no external endpoints.
use super::super::supervisor_tests::{spawn_with_seed, Running};
use super::*;

async fn bot_host(env: &Env) -> (Running, u16, String, String) {
    let (mut seed, _) = test_seed(env.data_dir());
    Arc::get_mut(&mut seed).unwrap().bots_enabled = true;
    let mut running = spawn_with_seed(
        env,
        OrchestratorHostMode::Auto,
        test_timings(),
        seed.control.clone(),
        TermHooks::default(),
        seed,
    );
    let (_, port) = wait_hosting(&mut running.status).await;
    let token = orchestrator_manifest::read_active_endpoint(env.data_dir())
        .unwrap()
        .1;
    let bridge = env.manifest().unwrap()["bridge"]["token"]
        .as_str()
        .unwrap()
        .to_owned();
    (running, port, token, bridge)
}

async fn call_json(mcp: &Mcp, tool: &str, args: Value) -> Value {
    let (failed, text) = mcp.call(tool, args).await;
    assert!(!failed, "{tool}: {text}");
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("{tool}: {text}"))
}

#[tokio::test]
async fn bot_tools_and_mesh_work_without_desktop_and_keep_permissions_separate() {
    let env = Env::new();
    let (running, port, token, bridge) = bot_host(&env).await;
    let full = Mcp::open(port, "/mcp-full", &token).await;
    let core = Mcp::open(port, "/mcp", &token).await;
    let bot = call_json(
        &full,
        "create_bot",
        json!({"name":"Helper","engineId":"codex"}),
    )
    .await;
    assert_eq!(bot["remoteShared"], false, "{bot}");
    assert_eq!(bot["remotePolicy"], "ask_origin");
    assert_eq!(bot["autoApproveKinds"], json!([]));
    let id = bot["botId"].as_str().unwrap();
    let (failed, _) = core.call("get_bot", json!({"bot":id})).await;
    assert!(failed, "core cannot invoke a full-only tool");
    let contacts = call_json(&core, "list_contacts", json!({})).await;
    assert_eq!(contacts["groups"][0]["bots"][0]["id"], id);
    let own = Mcp::open(port, &format!("/mcp-full?acpChatId=bot-{id}"), &token).await;
    let denied = call_json(&own, "update_bot", json!({"bot":id,"engineId":"claude"})).await;
    assert_eq!(denied["error"]["code"], "BOT_SELF_RESET");
    // Lost desktop control link: never restart a remote relay as a fresh local message.
    let args = json!({"bot":"unknown","text":"offline"});
    assert_eq!(
        own.call("message_contact", args.clone()).await,
        (true, desktop_not_running_text("message_contact"))
    );
    // A replacement desktop also uses this common handler. It cannot reconstruct
    // the caller's original policy, so reject before even resolving a contact.
    let reply = cc_panes_orchestrator::bot_operations::message_contact(
        running.seed.bots.get().cloned(),
        serde_json::from_value(args).unwrap(),
        Some(id.into()),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&reply).unwrap()["error"]["code"],
        "BOT_CALLER_UNAVAILABLE"
    );
    let updated = call_json(
        &full,
        "update_bot",
        json!({"bot":id,"name":"Editor","persona":"hi"}),
    )
    .await;
    assert_eq!(updated["name"], "Editor");
    let saved = call_json(&full, "get_bot", json!({"bot":"Editor"})).await;
    assert_eq!(saved["persona"], "hi");

    let session = format!("Bearer {token}");
    let primary = format!("Bearer {bridge}");
    let ordinary = [("Authorization", session.as_str())];
    let trusted = [("Authorization", primary.as_str())];
    assert_eq!(
        request(port, "GET", "/mesh/bots", &[], None).await.status,
        401
    );
    assert_eq!(
        request(port, "GET", "/mesh/bots", &ordinary, None)
            .await
            .json(),
        json!([])
    );
    let message = format!("/mesh/bots/{id}/messages");
    let reply = request(
        port,
        "POST",
        &message,
        &ordinary,
        Some(&json!({"text":"not shared"})),
    )
    .await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert_eq!(reply.json()["code"], "BOT_REMOTE_DENIED");
    let path = format!("/mesh/bots/{id}");
    let patch = json!({"remotePolicy":"full","confirmFull":true,"remoteShared":true});
    assert_eq!(
        request(port, "PATCH", &path, &ordinary, Some(&patch))
            .await
            .status,
        401
    );
    assert_eq!(
        request(
            port,
            "PATCH",
            &path,
            &trusted,
            Some(&json!({"remotePolicy":"full"}))
        )
        .await
        .status,
        400
    );
    let shared = request(
        port,
        "PATCH",
        &path,
        &trusted,
        Some(&json!({"remoteShared":true,"remotePolicy":"deny"})),
    )
    .await;
    assert_eq!(shared.status, 200, "{}", shared.body);
    let renamed = call_json(&full, "update_bot", json!({"bot":id,"name":"New"})).await;
    assert_eq!(renamed["remotePolicy"], "deny");
    assert_eq!(renamed["remoteShared"], true);
    assert_eq!(
        request(port, "GET", "/mesh/bots", &ordinary, None)
            .await
            .json()[0]["name"],
        "New"
    );
    for engine in ["dsh", "claude"] {
        let dsh = call_json(
            &full,
            "create_bot",
            json!({"name":engine,"engineId":engine}),
        )
        .await;
        assert!(dsh["botId"].is_string(), "{dsh}");
        let unavailable = call_json(
            &core,
            "message_contact",
            json!({"bot":engine,"text":"offline"}),
        )
        .await;
        assert_eq!(
            unavailable["error"]["code"], "DESKTOP_REQUIRED",
            "{unavailable}"
        );
    }
    // Native-only engines still travel over the private desktop bridge. This
    // isolated echo endpoint verifies forwarding without ever starting a native CLI.
    let endpoint = super::bridge_proxy_tests::desktop_server().await;
    let desktop = super::forwarding_tests::Desktop::connect_with_bridge(
        &running.control,
        true,
        Some(endpoint),
    )
    .await;
    let native = call_json(&full, "get_bot", json!({"bot":"claude"})).await;
    let path = format!("/mesh/bots/{}/messages", native["botId"].as_str().unwrap());
    let response = request(
        port,
        "POST",
        &path,
        &trusted,
        Some(&json!({"text":"fixture"})),
    )
    .await;
    assert_eq!(response.status, 202, "{}", response.body);
    assert_eq!(response.json()["uri"], path);
    drop(desktop);
    stop(running).await;
}

#[tokio::test]
async fn mesh_messages_are_refused_not_acked_once_idle_shutdown_began() {
    let env = Env::new();
    let (running, port, token, bridge) = bot_host(&env).await;
    let full = Mcp::open(port, "/mcp-full", &token).await;
    let bot = call_json(
        &full,
        "create_bot",
        json!({"name":"Helper","engineId":"codex"}),
    )
    .await;
    let id = bot["botId"].as_str().unwrap();
    let primary = format!("Bearer {bridge}");
    let trusted = [("Authorization", primary.as_str())];
    let patch = json!({"remotePolicy":"full","confirmFull":true,"remoteShared":true});
    let shared = request(
        port,
        "PATCH",
        &format!("/mesh/bots/{id}"),
        &trusted,
        Some(&patch),
    )
    .await;
    assert_eq!(shared.status, 200, "{}", shared.body);
    assert!(running.seed.daemon.hosted_work().stop_if_idle(|| true));
    let message = json!({"text":"late","promptId":"late-1"});
    let reply = request(
        port,
        "POST",
        &format!("/mesh/bots/{id}/messages"),
        &trusted,
        Some(&message),
    )
    .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["code"], "HOST_STOPPING");
    let mesh = running.seed.bots.get().unwrap();
    assert!(
        mesh.inbound_message(id, "late-1").is_err(),
        "never recorded"
    );
    assert_eq!(running.seed.daemon.hosted_work().inflight(), 0);
    stop(running).await;
}

#[cfg(unix)]
#[test]
fn mesh_turn_uses_a_real_fixture_process_and_reuses_one_bot_thread() {
    const FLAG: &str = "CCPANES_BOT_FIXTURE";
    if std::env::var_os(FLAG).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .current_dir(dir.path())
            .env_clear()
            .env(FLAG, "1")
            .env("HOME", dir.path())
            .env("CCPANES_CONFIG_DIR", dir.path().join("config"))
            .env("TMPDIR", dir.path())
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(isolated_turn());
}

/// An acked outbound message keeps the daemon busy until its reply tracking
/// ends; once shutdown began, a send is refused before any delivery.
#[cfg(unix)]
async fn outbound_tracking_is_hosted_work(running: &Running, id: &str) {
    use cc_panes_core::services::bot_mesh::outbound::{SendRequest, Sender};
    use cc_panes_core::services::hosted_work::HOST_STOPPING;
    let mesh = running.seed.bots.get().unwrap().clone();
    let work = running.seed.daemon.hosted_work();
    let sender = || Sender {
        label: "desktop".into(),
        caller_bot: None,
        agent: false,
    };
    let send = |device: Option<&str>, prompt: &str| SendRequest {
        device_id: device.map(str::to_owned),
        bot_id: id.to_owned(),
        text: "tracked".into(),
        prompt_id: Some(prompt.to_owned()),
    };
    let entry = mesh.send(send(None, "tracked-1"), sender()).await.unwrap();
    let poll = |done: Box<dyn Fn() -> bool + Send>| async move {
        tokio::time::timeout(WAIT, async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .is_ok()
    };
    let (inbound, key) = (mesh.clone(), entry.id.clone());
    let bot = id.to_owned();
    assert!(
        poll(Box::new(move || inbound
            .inbound_message(&bot, &key)
            .is_ok_and(|m| m.status.is_terminal())))
        .await
    );
    // The inbound turn's own ticket is released right after it publishes.
    let counter = work.clone();
    assert!(poll(Box::new(move || counter.inflight() <= 1)).await);
    assert!(
        !mesh.outbox_entry(&entry.id).unwrap().status.is_terminal(),
        "reply tracking has not polled yet"
    );
    assert_eq!(work.inflight(), 1, "acked and still tracking");
    assert!(!work.stop_if_idle(|| true));
    let counter = work.clone();
    assert!(poll(Box::new(move || counter.inflight() == 0)).await);
    assert!(mesh.outbox_entry(&entry.id).unwrap().status.is_terminal());

    // Shutdown first: refused before even resolving the (unpaired) peer.
    assert!(work.stop_if_idle(|| true));
    let refused = mesh
        .send(send(Some("unpaired-device"), "late-2"), sender())
        .await
        .unwrap_err();
    assert_eq!(refused.code(), Some(HOST_STOPPING));
    assert!(mesh.outbox_entry("late-2").is_none());
    assert_eq!(work.inflight(), 0);
}

#[cfg(unix)]
async fn isolated_turn() {
    let env = Env::new();
    let chats = env.data_dir().join("agent-chats");
    std::fs::create_dir_all(&chats).unwrap();
    let script = r#"
import json,sys
def emit(data):
    print(json.dumps(dict(jsonrpc="2.0",**data)),flush=True)
for line in sys.stdin:
    msg=json.loads(line)
    if "id" not in msg: continue
    method=msg.get("method")
    result={}
    if method=="initialize":
        result={"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":True}}}
    if method=="session/new":
        with open("fixture-starts","a") as f: f.write("1")
        result={"sessionId":"test-only-bot-thread"}
    if method=="session/prompt":
        update={"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"local fixture reply"}}
        emit({"method":"session/update","params":{"sessionId":"test-only-bot-thread","update":update}})
        result={"stopReason":"end_turn"}
    emit({"id":msg["id"],"result":result})
"#;
    let engines = json!([{
        "id":"test-only","label":"Test only","executable":"python3",
        "args":["-I","-S","-u","-c",script],"env":{"HOME":env.data_dir()}
    }]);
    std::fs::write(chats.join("engines.json"), engines.to_string()).unwrap();
    let (running, port, token, _) = bot_host(&env).await;
    let full = Mcp::open(port, "/mcp-full", &token).await;
    let bot = call_json(
        &full,
        "create_bot",
        json!({"name":"Fixture","engineId":"test-only"}),
    )
    .await;
    let id = bot["botId"].as_str().unwrap();
    let core = Mcp::open(port, "/mcp", &token).await;
    for _ in 0..2 {
        let reply = call_json(
            &core,
            "message_contact",
            json!({"bot":id,"text":"test","timeoutSecs":30}),
        )
        .await;
        assert_eq!(reply["entry"]["status"], "done", "{reply}");
        assert_eq!(reply["entry"]["reply"], "local fixture reply");
    }
    outbound_tracking_is_hosted_work(&running, id).await;
    // A separate desktop service sees the same files, but does not own the engine.
    let other = cc_panes_core::services::BotService::new(
        env.data_dir().join("bots"),
        Arc::new(cc_panes_core::services::AcpChatService::new(chats)),
        running.seed.app_paths.clone(),
    );
    assert_eq!(
        other.new_thread(id).await.unwrap_err().code(),
        Some("BOT_BUSY")
    );
    assert_eq!(other.delete(id).await.unwrap_err().code(), Some("BOT_BUSY"));
    let starts = env
        .data_dir()
        .join("bots")
        .join(id)
        .join("home/fixture-starts");
    assert_eq!(std::fs::read_to_string(starts).unwrap(), "1");
    assert_eq!(
        running
            .seed
            .bots
            .get()
            .unwrap()
            .bots()
            .get(id)
            .unwrap()
            .acp_session_id
            .as_deref(),
        Some("test-only-bot-thread")
    );
    running
        .seed
        .shared_acp()
        .stop(&format!("bot-{id}"))
        .await
        .unwrap();
    stop(running).await;
}
