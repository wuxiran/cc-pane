//! Exercise real mounts, an isolated subprocess, and a second ACP owner. No
//! production CLI, login, desktop UI or persistent workspace is involved.
use super::super::{
    supervisor_tests::{spawn_with_seed, Running},
    TermHooks,
};
use super::{request, stop, test_seed, test_timings, wait_hosting, Env, WAIT};
use cc_panes_core::{
    events::NoopEmitter,
    models::orchestrator_settings::OrchestratorHostMode,
    services::{acp_engine, AcpChatService},
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const FIXTURE: &str = r#"
import json,sys,os
def send(**msg):
 print(json.dumps(dict(jsonrpc="2.0",**msg)), flush=True)
def complete(reason):
 global active
 send(id=active,result={"stopReason":reason})
 active=None
active=None
for line in sys.stdin:
 req=json.loads(line)
 method=req.get("method")
 i=req.get("id")
 if method=="initialize": send(id=i,result={"protocolVersion":1,"agentCapabilities":{}})
 elif method=="session/new":
  send(id=i,result={"sessionId":"fixture-"+str(os.getpid())})
 elif method=="session/prompt":
  active=i
  send(id="approval",method="session/request_permission",params={"toolCall":{"toolCallId":"t","kind":"execute"},"options":[{"optionId":"allow","kind":"allow_once","name":"Allow"}]})
 elif method=="session/cancel" and active!=None: complete("cancelled")
 elif not method and i=="approval" and active!=None:
  if req["result"]["outcome"].get("optionId")=="allow":
   send(method="session/update",params={"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"fixture-ok"}}})
  complete("end_turn")
"#;

async fn launch(env: &Env) -> (Running, u16, String, String) {
    let (mut seed, _) = test_seed(env.data_dir());
    Arc::get_mut(&mut seed).unwrap().acp_enabled = true;
    assert!(seed.acp.get().is_none());
    let root = env.data_dir().join("agent-chats");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("engines.json"), json!([{
        "id":"local-fixture","label":"Fixture","executable":if cfg!(windows) {"python"} else {"python3"},
        "args":["-I","-u","-c",FIXTURE]
    }]).to_string()).unwrap();
    let mut running = spawn_with_seed(
        env,
        OrchestratorHostMode::Auto,
        test_timings(),
        Arc::default(),
        TermHooks::default(),
        seed,
    );
    let (_, port) = wait_hosting(&mut running.status).await;
    let endpoint = env.manifest().unwrap();
    assert_eq!(endpoint["daemonAcp"], true);
    let (session, bridge) = (
        endpoint["mcpServers"]["ccpanes"]["headers"]["Authorization"]
            .as_str()
            .unwrap()
            .to_string(),
        format!("Bearer {}", endpoint["bridge"]["token"].as_str().unwrap()),
    );
    (running, port, session, bridge)
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
async fn stream(port: u16, token: &str, id: &str, after: u64) -> Socket {
    let mut req = format!("ws://127.0.0.1:{port}/acp/ws/{id}?afterSeq={after}")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("authorization", token.parse().unwrap());
    timeout(WAIT, tokio_tungstenite::connect_async(req))
        .await
        .unwrap()
        .unwrap()
        .0
}

async fn next(socket: &mut Socket, kind: &str) -> Value {
    timeout(WAIT, async {
        loop {
            let frame = socket.next().await.unwrap().unwrap();
            let value: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value["kind"] == kind || value["type"] == kind {
                return value;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {kind}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_acp_headless_chat_web_replay_permission_and_desktop_cancel() {
    let env = Env::new();
    let (running, port, session, bridge) = launch(&env).await;
    let auth = [
        ("Authorization", bridge.as_str()),
        ("x-ccpanes-origin", "device%3APhone"),
    ];
    let cwd = env.data_dir().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let launch = json!({"engineId":"local-fixture","cwd":cwd});
    let response = request(port, "POST", "/acp/chats", &auth, Some(&launch)).await;
    assert_eq!(response.status, 200, "{}", response.body);
    let snapshot = response.json()["snapshot"].clone();
    let id = snapshot["chatId"].as_str().unwrap();
    assert!(id.starts_with("mobile-"));
    let path = format!("/acp/chats/{id}");
    let desktop = format!("/acp/desktop/{id}");
    let get = json!({"op":"get"});
    assert_eq!(
        request(
            port,
            "POST",
            &desktop,
            &[("Authorization", &session)],
            Some(&get)
        )
        .await
        .status,
        401
    );
    let same = request(port, "POST", &desktop, &auth, Some(&get)).await;
    assert_eq!(same.json()["snapshot"], snapshot);
    let mut socket = stream(port, &bridge, id, 0).await;
    let synced = next(&mut socket, "synchronized").await;
    let after = synced["lastSeq"].as_u64().unwrap();
    drop(socket);
    let prompt = json!({"blocks":[{"type":"text","text":"fixture"}],"promptId":"p1"});
    let result = request(
        port,
        "POST",
        &format!("{path}/prompt"),
        &auth,
        Some(&prompt),
    )
    .await;
    assert_eq!(result.status, 200, "{}", result.body);
    let mut socket = stream(port, &bridge, id, after).await;
    let observed = next(&mut socket, "user_prompt").await;
    assert_eq!(observed["payload"]["origin"], "device:Phone");
    let permission = next(&mut socket, "permission_request").await;
    // A desktop upgrade or manifest self-check must not stop a turn in flight.
    running.seed.register_busy_probes();
    assert!(running.seed.shared_acp().has_active_turns_now());
    // The turn holds its admission ticket until it ends.
    assert_eq!(running.seed.daemon.hosted_work().inflight(), 1);
    assert!(!running.seed.daemon.shutdown_if_idle(None));
    assert!(!*running.seed.daemon.shutdown_signal().borrow());
    let req = json!({"op":"permission","requestKey":permission["payload"]["requestKey"],"optionId":"allow"});
    let approved = request(port, "POST", &desktop, &auth, Some(&req)).await;
    assert_eq!(approved.status, 200, "{}", approved.body);
    assert!(next(&mut socket, "update")
        .await
        .to_string()
        .contains("fixture-ok"));
    next(&mut socket, "turn_ended").await;
    timeout(WAIT, async {
        while running.seed.shared_acp().has_active_turns_now() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("an idle chat between turns is not active work");
    let work = running.seed.daemon.hosted_work();
    timeout(WAIT, async {
        while work.inflight() != 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a finished turn releases its ticket");
    let duplicate = request(
        port,
        "POST",
        &format!("{path}/prompt"),
        &auth,
        Some(&prompt),
    )
    .await;
    assert_eq!(duplicate.json()["duplicate"], true);
    let next_prompt =
        json!({"op":"prompt","blocks":[{"type":"text","text":"second"}],"promptId":"p2"});
    let sent = request(port, "POST", &desktop, &auth, Some(&next_prompt)).await;
    assert_eq!(sent.status, 200, "{}", sent.body);
    next(&mut socket, "permission_request").await;
    assert_eq!(
        request(
            port,
            "POST",
            &format!("{path}/cancel"),
            &auth,
            Some(&json!({}))
        )
        .await
        .status,
        200
    );
    next(&mut socket, "turn_ended").await;
    // Once an idle shutdown has begun, a new turn is refused (retryable), not
    // started and then cut off.
    timeout(WAIT, async {
        while !work.stop_if_idle(|| true) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("idle after the cancelled turn");
    let third = json!({"op":"prompt","blocks":[{"type":"text","text":"third"}],"promptId":"p3"});
    let refused = request(port, "POST", &desktop, &auth, Some(&third)).await;
    assert_eq!(refused.status, 503, "{}", refused.body);
    assert_eq!(refused.json()["code"], "HOST_STOPPING");
    assert_eq!(
        request(port, "DELETE", &path, &auth, None).await.status,
        200
    );
    assert!(request(port, "POST", &desktop, &auth, Some(&get))
        .await
        .json()
        .is_null());
    drop(socket);
    running.seed.shared_acp().cleanup_all().await;
    stop(running).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_acp_rejects_duplicate_owners_and_desktop_only_engines() {
    let env = Env::new();
    let (running, port, _, bridge) = launch(&env).await;
    let auth = [("Authorization", bridge.as_str())];
    let cwd = env.data_dir().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let launch = json!({"engineId":"local-fixture","cwd":cwd});
    let action = json!({"op":"start","launch":launch});
    let path = "/acp/desktop/tab-A";
    let started = request(port, "POST", path, &auth, Some(&action)).await;
    assert_eq!(started.status, 200, "{}", started.body);
    let duplicate = request(port, "POST", path, &auth, Some(&action)).await;
    assert_eq!(duplicate.status, 409);
    let local = AcpChatService::new(env.data_dir().join("agent-chats"));
    let engine = acp_engine::engine_spec(&running.seed.app_paths, "local-fixture").unwrap();
    let spec = acp_engine::resolve_engine_launch(&engine, cwd.to_str().unwrap()).unwrap();
    let result = local
        .start(Arc::new(NoopEmitter), "tab-A".into(), spec.clone())
        .await;
    assert_eq!(result.unwrap_err().code(), Some("ACP_CHAT_OWNED"));
    let mut resume = spec.clone();
    resume.resume_acp_session_id = Some(
        started.json()["snapshot"]["acpSessionId"]
            .as_str()
            .unwrap()
            .into(),
    );
    assert_eq!(
        local
            .start(Arc::new(NoopEmitter), "other-tab".into(), resume)
            .await
            .unwrap_err()
            .code(),
        Some("ACP_CHAT_OWNED")
    );
    assert_eq!(
        request(port, "POST", path, &auth, Some(&json!({"op":"stop"})))
            .await
            .status,
        200
    );
    local
        .start(Arc::new(NoopEmitter), "tab-A".into(), spec)
        .await
        .unwrap();
    local.cleanup_all().await;
    for engine in ["claude", "dsh"] {
        let body = json!({"engineId":engine,"cwd":cwd});
        let response = request(port, "POST", "/acp/chats", &auth, Some(&body)).await;
        assert_eq!(response.status, 503);
        assert_eq!(response.json()["code"], "ACP_DESKTOP_REQUIRED");
    }
    // 选了运行配置而桌面端没开：明确拒绝，不能悄悄用默认账号启动。
    let body = json!({"engineId":"local-fixture","cwd":cwd,"launchProfileId":"work"});
    let response = request(port, "POST", "/acp/chats", &auth, Some(&body)).await;
    assert_eq!(response.status, 503);
    assert_eq!(response.json()["code"], "ACP_DESKTOP_REQUIRED");
    // 换运行配置只能由桌面窗口做：窗口没开就拒绝，不碰会话。
    let path = "/acp/sessions/s-1/switch-profile";
    let body = json!({"launchProfileId":"work"});
    let response = request(port, "POST", path, &auth, Some(&body)).await;
    assert_eq!(response.status, 503);
    assert_eq!(response.json()["code"], "WINDOW_UNAVAILABLE");
    for reserved in ["bot-123", "auto-456", "bot%2D123"] {
        let path = format!("/acp/chats/{reserved}/permission");
        assert_eq!(
            request(port, "POST", &path, &auth, Some(&json!({})))
                .await
                .status,
            403
        );
    }
    running.seed.shared_acp().cleanup_all().await;
    stop(running).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_acp_reattaches_the_same_process_after_host_handover() {
    let env = Env::new();
    let (mut running, port, _, bridge) = launch(&env).await;
    let auth = [("Authorization", bridge.as_str())];
    let cwd = env.data_dir().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let action = json!({"op":"start","launch":{"engineId":"local-fixture","cwd":cwd}});
    let path = "/acp/desktop/tab-request";
    let started = request(port, "POST", path, &auth, Some(&action))
        .await
        .json();
    let pid = started["snapshot"]["acpSessionId"].clone();
    assert!(pid.as_str().is_some_and(|id| id.starts_with("fixture-")));
    running.control.host_link().request_handover();
    super::until(&mut running.status, "handed over", |s| s.terms.len() == 1).await;
    let (_, next) = wait_hosting(&mut running.status).await;
    let new_bridge = format!(
        "Bearer {}",
        env.manifest().unwrap()["bridge"]["token"].as_str().unwrap()
    );
    let get = json!({"op":"get"});
    assert_eq!(
        request(next, "POST", path, &auth, Some(&get)).await.status,
        401
    );
    let current = [("Authorization", new_bridge.as_str())];
    let attached = request(next, "POST", path, &current, Some(&get))
        .await
        .json();
    assert_eq!(attached["snapshot"]["acpSessionId"], pid);
    let mobile = request(next, "GET", "/acp/chats/tab-request", &current, None)
        .await
        .json();
    assert_eq!(mobile["snapshot"], attached["snapshot"]);
    let mut socket = stream(
        next,
        &new_bridge,
        "tab-request",
        started["lastSeq"].as_u64().unwrap(),
    )
    .await;
    self::next(&mut socket, "synchronized").await;
    assert_eq!(
        request(next, "POST", path, &current, Some(&json!({"op":"stop"})))
            .await
            .status,
        200
    );
    drop(socket);
    running.seed.shared_acp().cleanup_all().await;
    stop(running).await;
}
