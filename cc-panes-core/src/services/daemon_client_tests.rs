use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use crate::models::CliTool;
use crate::models::TerminalBufferMode;
use crate::services::terminal_service::SessionStatus;

use super::*;

#[test]
fn legacy_daemon_status_without_binary_identity_remains_readable() {
    let status: TerminalDaemonStatus = serde_json::from_str(
        r#"{
            "status":"ok", "version":"0.1.0", "pid":42,
            "addr":"127.0.0.1:1", "startedAt":2000, "sessionCount":0
        }"#,
    )
    .unwrap();
    assert_eq!(status.binary_sha256, None);
}

#[test]
fn flow_diagnostics_are_read_from_the_daemon_not_the_desktop() {
    let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
    let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
    let (addr, rx) = spawn_response_server(http_json_response("200 OK", &body));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    let diagnostics = client
        .get_terminal_flow_diagnostics("session-1")
        .unwrap()
        .unwrap();
    assert_eq!(diagnostics.session_id, "session-1");
    assert_eq!(diagnostics.in_flight_bytes, 0);
    assert!(rx
        .recv()
        .unwrap()
        .starts_with("GET /api/sessions/session-1/output-flow HTTP/1.1"));
}

#[test]
fn flow_diagnostics_missing_on_legacy_daemon_are_unavailable() {
    let (addr, _rx) = spawn_response_server(http_json_response("404 Not Found", "{}"));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    assert!(client
        .get_terminal_flow_diagnostics("session-1")
        .unwrap()
        .is_none());
}

/// 单连接上连续服务 `responses.len()` 个请求（HTTP/1.1 keep-alive），用于验证连接复用。
fn spawn_keepalive_server(responses: Vec<String>) -> (SocketAddr, mpsc::Receiver<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let addr = listener.local_addr().expect("local addr");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept client");
        let mut served = 0;
        let mut pending = Vec::new();
        let mut chunk = [0_u8; 1024];
        for response in responses {
            // 读完一个请求头（测试请求无 body）。
            while find_crlf(&pending, b"\r\n\r\n").is_none() {
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    return;
                }
                pending.extend_from_slice(&chunk[..n]);
            }
            let end = find_crlf(&pending, b"\r\n\r\n").unwrap() + 4;
            pending.drain(..end);
            stream
                .write_all(response.as_bytes())
                .expect("write response");
            served += 1;
            tx.send(served).ok();
        }
    });
    (addr, rx)
}

#[test]
fn sequential_requests_reuse_one_keepalive_connection() {
    let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
    let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
    let (addr, rx) = spawn_keepalive_server(vec![
        http_json_response("200 OK", &body),
        http_json_response("200 OK", &body),
    ]);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");

    assert!(client.get_terminal_flow_diagnostics("session-1").is_ok());
    assert_eq!(
        client.idle_connections(),
        1,
        "connection goes back to the pool"
    );
    assert!(client.get_terminal_flow_diagnostics("session-1").is_ok());

    // 同一条连接上服务了两个请求：accept 只发生一次，served 计数到 2。
    assert_eq!(rx.recv().unwrap(), 1);
    assert_eq!(rx.recv().unwrap(), 2);
}

#[test]
fn headerless_204_is_framed_as_empty_and_keeps_the_connection() {
    // hyper 的 204 没有 Content-Length / Transfer-Encoding，连接保持打开。
    // 回归：按「读到关闭」处理会卡到读超时，write/resize/kill 全部失败。
    let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
    let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
    let (addr, rx) = spawn_keepalive_server(vec![
        "HTTP/1.1 204 No Content\r\ndate: Sun, 12 Oct 2026 00:00:00 GMT\r\n\r\n".to_string(),
        http_json_response("200 OK", &body),
    ]);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");

    let started = std::time::Instant::now();
    client
        .write_session("session-1", "x")
        .expect("204 without framing headers must not wait for close");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "must not block until read timeout: {:?}",
        started.elapsed()
    );
    assert_eq!(
        client.idle_connections(),
        1,
        "204 connection goes back to the pool"
    );
    assert!(client.get_terminal_flow_diagnostics("session-1").is_ok());
    assert_eq!(rx.recv().unwrap(), 1);
    assert_eq!(rx.recv().unwrap(), 2);
}

#[test]
fn stale_pooled_connection_is_retried_on_a_fresh_one() {
    // 第一台服务器只服务一个请求然后关闭连接（模拟 daemon 回收 keep-alive）。
    let (addr, _rx) = spawn_response_server(http_json_response("404 Not Found", "{}"));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    assert!(client
        .get_terminal_flow_diagnostics("session-1")
        .unwrap()
        .is_none());
    assert_eq!(client.idle_connections(), 1);
    // 等对端关闭落到客户端。
    thread::sleep(Duration::from_millis(50));

    // 第二台服务器在同一地址上接管：客户端先用池中的死连接失败，再换新连接成功。
    let listener = TcpListener::bind(addr).expect("rebind test server");
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept client");
        let mut chunk = [0_u8; 1024];
        let mut pending = Vec::new();
        while find_crlf(&pending, b"\r\n\r\n").is_none() {
            let n = stream.read(&mut chunk).expect("read request");
            if n == 0 {
                return;
            }
            pending.extend_from_slice(&chunk[..n]);
        }
        stream
            .write_all(http_json_response("404 Not Found", "{}").as_bytes())
            .expect("write response");
    });
    assert!(client
        .get_terminal_flow_diagnostics("session-1")
        .unwrap()
        .is_none());
}

#[test]
fn chunked_responses_are_decoded_and_keep_the_connection() {
    let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
    flow.note_sent(Some(7));
    let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
    let (first, second) = body.split_at(20);
    let chunked = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
        first.len(),
        first,
        second.len(),
        second
    );
    let (addr, _rx) = spawn_keepalive_server(vec![chunked]);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    let diagnostics = client
        .get_terminal_flow_diagnostics("session-1")
        .unwrap()
        .unwrap();
    assert_eq!(diagnostics.in_flight_bytes, 7);
    assert_eq!(client.idle_connections(), 1);
}

#[test]
fn responses_without_framing_are_read_to_close_and_not_pooled() {
    let flow = crate::services::terminal_output_flow::OutputFlowGate::new();
    let body = serde_json::to_string(&flow.diagnostics("session-1")).unwrap();
    let (addr, _rx) = spawn_response_server(format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{body}"
    ));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    assert!(client
        .get_terminal_flow_diagnostics("session-1")
        .unwrap()
        .is_some());
    assert_eq!(client.idle_connections(), 0);
}

/// 「未脱敏」三态的来源：daemon 明确答 null 才是未路由，旧 daemon 的 404 是答不了。
#[test]
fn redaction_route_distinguishes_not_routed_from_unsupported() {
    let (addr, _rx) = spawn_response_server(http_json_response("200 OK", "null"));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    assert_eq!(client.get_redaction_route("pty-1").unwrap(), Some(None));

    let (addr, _rx) = spawn_response_server(empty_response("404 Not Found"));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    assert_eq!(client.get_redaction_route("pty-1").unwrap(), None);

    let body =
        r#"{"distinct":1,"byKind":{"openai_key":1},"replacements":2,"requests":1,"passthrough":0}"#;
    let (addr, _rx) = spawn_response_server(http_json_response("200 OK", body));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret");
    let stats = client
        .get_redaction_route("pty-1")
        .unwrap()
        .flatten()
        .unwrap();
    assert_eq!(stats.distinct, 1);
}

#[test]
fn redaction_route_status_wire_format() {
    use crate::services::redact_gateway::{RedactionRouteStatus, RedactionStats};
    assert_eq!(
        serde_json::to_value(RedactionRouteStatus::NotRouted).unwrap(),
        serde_json::json!({ "status": "notRouted" })
    );
    assert_eq!(
        serde_json::to_value(RedactionRouteStatus::Unknown).unwrap(),
        serde_json::json!({ "status": "unknown" })
    );
    let routed = serde_json::to_value(RedactionRouteStatus::Routed {
        stats: RedactionStats::default(),
    })
    .unwrap();
    assert_eq!(routed["status"], "routed");
    assert_eq!(routed["stats"]["distinct"], 0);
}

fn http_json_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    )
}

fn empty_response(status: &str) -> String {
    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n")
}

fn spawn_response_server(response: String) -> (SocketAddr, mpsc::Receiver<String>) {
    spawn_response_server_with_delay(response, Duration::ZERO)
}

/// 读完请求后先 sleep 再写响应，用于模拟 daemon 侧慢操作。
fn spawn_response_server_with_delay(
    response: String,
    delay: Duration,
) -> (SocketAddr, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let addr = listener.local_addr().expect("local addr");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept client");
        let mut request_bytes = Vec::new();
        let mut chunk = [0_u8; 1024];
        let mut header_end = None;
        while header_end.is_none() {
            let n = stream.read(&mut chunk).expect("read request");
            if n == 0 {
                break;
            }
            request_bytes.extend_from_slice(&chunk[..n]);
            header_end = request_bytes
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .map(|index| index + 4);
        }
        if let Some(header_end) = header_end {
            let headers = String::from_utf8_lossy(&request_bytes[..header_end]);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            let body_read = request_bytes.len().saturating_sub(header_end);
            let mut remaining = content_length.saturating_sub(body_read);
            while remaining > 0 {
                let n = stream.read(&mut chunk).expect("read request body");
                if n == 0 {
                    break;
                }
                request_bytes.extend_from_slice(&chunk[..n]);
                remaining = remaining.saturating_sub(n);
            }
        }
        let request = String::from_utf8(request_bytes).expect("utf8 request");
        tx.send(request).ok();
        if !delay.is_zero() {
            thread::sleep(delay);
        }
        stream
            .write_all(response.as_bytes())
            .expect("write response");
    });
    (addr, rx)
}

fn test_create_request() -> CreateSessionRequest {
    CreateSessionRequest {
        launch_cwd: None,
        launch_id: Some("launch-1".to_string()),
        project_path: "/repo".to_string(),
        cols: 100,
        rows: 40,
        workspace_name: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: Default::default(),
        launch_profile_id: None,
        workspace_path: None,
        workspace_snapshot_id: None,
        origin_layout_id: None,
        origin_tab_id: None,
        origin_terminal_pane_id: None,
        expected_saved_session_id: None,
        launch_claude: false,
        cli_tool: CliTool::None,
        resume_id: None,
        skip_mcp: false,
        append_system_prompt: None,
        initial_prompt: Some("inspect".to_string()),
        yolo_mode: None,
        adapter_options: None,
        extra_env: None,
        ssh: None,
        wsl: None,
        extra_mcp_servers: Vec::new(),
    }
}

#[test]
fn reads_daemon_client_from_manifest_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let manifest_path = dir.path().join("daemon-manifest.json");
    std::fs::write(
        &manifest_path,
        r#"{"addr":"127.0.0.1:1234","token":"abc","pid":42,"startedAt":100}"#,
    )
    .expect("write manifest");

    let client = TerminalDaemonClient::from_manifest_path(&manifest_path).expect("client");

    assert_eq!(client.addr, "127.0.0.1:1234");
    assert_eq!(client.token, "abc");
}

#[test]
fn websocket_urls_keep_process_connection_id_when_lease_identity_is_shared() {
    // 随附 web 服务共用桌面的租约身份，但 WS 连接身份必须仍是本进程的：
    // 否则桌面上报的 hidden 集合会连带掐断 web 的订阅（手机端冻结）。
    let client = TerminalDaemonClient::new("127.0.0.1:1234", "a b").with_instance_id("inst a");
    let own = urlencoding::encode(app_instance_id()).into_owned();

    assert_eq!(
        client.websocket_url("session/1"),
        format!("ws://127.0.0.1:1234/ws/session%2F1?token=a%20b&instanceId={own}")
    );
    assert!(client
        .websocket_control_url("web")
        .ends_with(&format!("&instanceId={own}")));
    assert_eq!(client.instance_id(), "inst a");
}

#[test]
fn sends_temporary_provider_secrets_to_daemon() {
    let response = http_json_response("204 No Content", "");
    let (addr, rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let supported = client
        .set_temporary_provider_secrets(&HashMap::from([(
            "p1/account/default/key".to_string(),
            "sk-pushed".to_string(),
        )]))
        .expect("provider secrets accepted");

    assert!(supported);
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/provider-secrets/temporary "));
    assert!(request.contains("Authorization: Bearer secret"));
    assert!(request.contains("\"p1/account/default/key\":\"sk-pushed\""));
}

#[test]
fn orchestrator_snapshot_is_fetched_with_auth_and_absent_on_legacy_daemons() {
    let body = r#"{"protocol":1,"host":{"role":"none","lifecycle":"stopped"}}"#;
    let (addr, rx) = spawn_response_server(http_json_response("200 OK", body));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let snapshot = client
        .orchestrator_snapshot()
        .expect("snapshot")
        .expect("present");
    assert_eq!(snapshot["host"]["role"], "none");
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("GET /api/orchestrator/snapshot "));
    assert!(request.contains("Authorization: Bearer secret"));

    // 旧 daemon 没有这条路由：不是错误，只是没有可补播的东西。
    let (addr, _rx) = spawn_response_server(http_json_response("404 Not Found", "{}"));
    let legacy =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    assert_eq!(
        legacy.orchestrator_snapshot().expect("legacy answers"),
        None
    );

    let (addr, _rx) = spawn_response_server(http_json_response(
        "401 Unauthorized",
        r#"{"error":"bad token"}"#,
    ));
    let rejected =
        TerminalDaemonClient::new(addr.to_string(), "wrong").with_timeout(Duration::from_secs(1));
    assert!(rejected.orchestrator_snapshot().is_err());
}

#[test]
fn legacy_daemon_without_provider_secret_route_is_reported_as_unsupported() {
    let response = http_json_response("404 Not Found", "");
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let supported = client
        .set_temporary_provider_secrets(&HashMap::new())
        .expect("legacy daemon answers");

    assert!(!supported);
}

#[test]
fn sends_temporary_ssh_password_to_daemon() {
    let response = http_json_response("204 No Content", "");
    let (addr, rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    client
        .set_temporary_ssh_password("machine-1", "temporary-secret")
        .expect("temporary password accepted");

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/ssh-credentials/temporary "));
    assert!(request.contains("Authorization: Bearer secret"));
    assert!(request.contains("\"machineId\":\"machine-1\""));
    assert!(request.contains("\"password\":\"temporary-secret\""));
}

// ===== checkpoint 上传（M3b-2）=====

fn test_checkpoint_payload() -> TerminalCheckpoint {
    TerminalCheckpoint {
        checkpoint_epoch: 7,
        anchor_seq: 5,
        snapshot_ansi: "PHOTO".to_string(),
        buffer_mode: TerminalBufferMode::Normal,
        cols: 80,
        rows: 24,
        checkpointed_at_ms: 1,
    }
}

#[test]
fn upload_checkpoint_maps_accepted_response() {
    let response = http_json_response("200 OK", r#"{"accepted":true,"anchorSeq":5}"#);
    let (addr, rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let outcome = client
        .upload_checkpoint("s1", &test_checkpoint_payload())
        .expect("upload outcome");
    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/s1/checkpoint "));
    assert!(request.contains("\"anchorSeq\":5"));
}

#[test]
fn upload_checkpoint_maps_structured_409_to_rejection_not_error() {
    let response = http_json_response("409 Conflict", r#"{"code":"STALE_ANCHOR"}"#);
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let outcome = client
        .upload_checkpoint("s1", &test_checkpoint_payload())
        .expect("rejection is an outcome, not an error");
    assert_eq!(outcome, StoreCheckpointOutcome::RejectedStaleAnchor);
}

/// SESSION_CLAIMED 等其他 409 不是拒收裁决：必须按错误上抛，不能被
/// 误映射成 stale（只读镜像会以为「照片只是旧了」而继续重拍）。
#[test]
fn upload_checkpoint_keeps_claim_conflict_as_error() {
    let response = http_json_response(
        "409 Conflict",
        r#"{"code":"SESSION_CLAIMED","message":"held","owner":"inst-b"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let error = client
        .upload_checkpoint("s1", &test_checkpoint_payload())
        .expect_err("claim conflict must stay an error");
    assert_eq!(error.code(), Some("SESSION_CLAIMED"));
}

/// 旧 daemon 无此路由：错误必须可区分（capability 探测点，前端首个命中后关断）。
#[test]
fn upload_checkpoint_flags_missing_route_as_unsupported() {
    let response = http_json_response("404 Not Found", r#"{"message":"no route"}"#);
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let error = client
        .upload_checkpoint("s1", &test_checkpoint_payload())
        .expect_err("missing route must error");
    assert_eq!(error.code(), Some("CHECKPOINT_UNSUPPORTED"));
}

/// 新 daemon 的结构化 NOT_FOUND = 会话真不存在，与旧 daemon 缺路由区分开。
#[test]
fn upload_checkpoint_distinguishes_session_not_found_from_missing_route() {
    let response = http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let error = client
        .upload_checkpoint("s1", &test_checkpoint_payload())
        .expect_err("missing session must error");
    assert!(matches!(error, AppError::NotFound(_)));
}

// ===== recovery-snapshot 读链（M3b-3）=====
//
// 分级与 upload 侧同款：结构化 NOT_FOUND = 会话真没了（Ok(None)，正常事件）；
// 无 code 的 404/405 = 旧 daemon 缺路由（CHECKPOINT_UNSUPPORTED，能力关断）。
// 两者搞混的后果不对称——把「会话没了」错判成「能力不支持」会让 app 对
// **所有**会话永久关掉 checkpoint 恢复，退回全量重放。

#[test]
fn paired_web_recovery_preserves_exact_string_epochs_and_resize_history() {
    let response = http_json_response(
        "200 OK",
        r#"{"checkpoint":{"checkpointEpoch":"18446744073709551615","anchorSeq":5,"snapshotAnsi":"PHOTO","bufferMode":"normal","cols":80,"rows":24,"checkpointedAtMs":1},"delta":"TAIL","bufferMode":"normal","endSeq":9,"checkpointEpoch":"18446744073709551615","deltaGeometry":{"cols":80,"rows":24},"deltaResizes":[{"offset":2,"cols":93,"rows":26}]}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "fixture");
    let snapshot = client.web_recovery_snapshot("s").unwrap().unwrap();
    assert_eq!(snapshot.checkpoint_epoch, u64::MAX);
    assert_eq!(snapshot.checkpoint.unwrap().checkpoint_epoch, u64::MAX);
    assert_eq!(snapshot.delta, "TAIL");
    assert_eq!(snapshot.delta_geometry.unwrap().cols, 80);
    assert_eq!(snapshot.delta_resizes[0].cols, 93);
}

#[test]
fn recovery_snapshot_parses_checkpoint_and_delta() {
    let response = http_json_response(
        "200 OK",
        r#"{"checkpoint":{"checkpointEpoch":7,"anchorSeq":5,"snapshotAnsi":"PHOTO","bufferMode":"normal","cols":80,"rows":24,"checkpointedAtMs":1},"delta":"TAIL","bufferMode":"normal","endSeq":9,"checkpointEpoch":7}"#,
    );
    let (addr, rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let snapshot = client
        .get_session_recovery_snapshot("s1")
        .expect("recovery snapshot")
        .expect("present snapshot");

    let checkpoint = snapshot.checkpoint.expect("checkpoint present");
    assert_eq!(checkpoint.snapshot_ansi, "PHOTO");
    assert_eq!(checkpoint.anchor_seq, 5);
    assert_eq!(snapshot.delta, "TAIL");
    assert_eq!(snapshot.end_seq, 9);
    assert_eq!(snapshot.checkpoint_epoch, 7);

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("GET /api/sessions/s1/recovery-snapshot "));
}

/// 无照片的会话：checkpoint 缺省为 null，delta 是全窗口——消费方只有一个形状。
#[test]
fn recovery_snapshot_tolerates_absent_checkpoint() {
    let response = http_json_response(
        "200 OK",
        r#"{"delta":"FULL","bufferMode":"normal","endSeq":3,"checkpointEpoch":0}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let snapshot = client
        .get_session_recovery_snapshot("s1")
        .expect("recovery snapshot")
        .expect("present snapshot");

    assert!(snapshot.checkpoint.is_none());
    assert_eq!(snapshot.delta, "FULL");
}

#[test]
fn recovery_snapshot_structured_not_found_is_ok_none() {
    let response = http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    assert!(client
        .get_session_recovery_snapshot("gone")
        .expect("missing session is not an error")
        .is_none());
}

#[test]
fn recovery_snapshot_bare_404_flags_missing_route_as_unsupported() {
    let response = http_json_response("404 Not Found", r#"{"message":"no route"}"#);
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let error = client
        .get_session_recovery_snapshot("s1")
        .expect_err("missing route must error");
    assert_eq!(error.code(), Some("CHECKPOINT_UNSUPPORTED"));
}

/// 旧 daemon 也可能把未知路由回成 405（路由表里有路径、没这个方法）。
#[test]
fn recovery_snapshot_405_flags_missing_route_as_unsupported() {
    let response = http_json_response("405 Method Not Allowed", r#"{"message":"nope"}"#);
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let error = client
        .get_session_recovery_snapshot("s1")
        .expect_err("missing route must error");
    assert_eq!(error.code(), Some("CHECKPOINT_UNSUPPORTED"));
}

// ===== 写权限租约（docs/61 阶段 2）=====

#[test]
fn authorized_requests_declare_instance_identity() {
    let response = http_json_response("204 No Content", "");
    let (addr, rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    let _ = client.write_session("s1", "hi");

    let request = rx.recv().expect("captured request");
    assert!(request.contains("X-CC-Panes-Instance: inst-a"));
}

#[test]
fn claim_returns_false_when_held_by_another_instance() {
    let response = http_json_response(
        "409 Conflict",
        r#"{"code":"SESSION_CLAIMED","owner":"inst-b"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(!client.claim_session("s1", None).expect("claim result"));
}

/// 老 daemon 没有 claim 路由。拒绝写入只会让功能倒退，所以 404 视为"允许"。
#[test]
fn claim_treats_missing_route_as_granted() {
    let response = http_json_response("404 Not Found", r#"{"code":"NOT_FOUND"}"#);
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(client.claim_session("s1", None).expect("claim result"));
}

#[test]
fn claim_returns_false_when_new_daemon_reports_missing_session() {
    let response = http_json_response(
        "404 Not Found",
        r#"{"code":"SESSION_NOT_FOUND","message":"session does not exist"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(!client.claim_session("s1", None).expect("claim result"));
}

/// 续租需要区分「会话没了」与「被别人持有」：前者不能当丢租上报。
#[test]
fn claim_outcome_distinguishes_vanished_session_from_foreign_owner() {
    let gone = http_json_response(
        "404 Not Found",
        r#"{"code":"SESSION_NOT_FOUND","message":"session does not exist"}"#,
    );
    let (addr, _rx) = spawn_response_server(gone);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));
    assert_eq!(
        client.claim_session_outcome("s1", None).expect("outcome"),
        ClaimOutcome::SessionGone
    );

    let held = http_json_response(
        "409 Conflict",
        r#"{"code":"SESSION_CLAIMED","owner":"inst-b"}"#,
    );
    let (addr, _rx) = spawn_response_server(held);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));
    assert_eq!(
        client.claim_session_outcome("s1", None).expect("outcome"),
        ClaimOutcome::HeldByOther
    );
}

#[test]
fn claim_sends_instance_id_and_ttl() {
    let response = http_json_response(
        "200 OK",
        r#"{"sessionId":"s1","owner":"inst-a","granted":true}"#,
    );
    let (addr, rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(client.claim_session("s1", Some(45_000)).expect("claim"));

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/s1/claim HTTP/1.1"));
    assert!(request.contains(r#""appInstanceId":"inst-a""#));
    assert!(request.contains(r#""ttlMs":45000"#));
}

#[test]
fn force_claim_sends_force_flag_and_accepts_forced_grant() {
    let response = http_json_response(
        "200 OK",
        r#"{"sessionId":"s1","owner":"inst-a","granted":true,"forced":true,"previousOwner":"inst-b"}"#,
    );
    let (addr, rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(client.force_claim_session("s1").expect("force claim"));

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/s1/claim HTTP/1.1"));
    assert!(request.contains(r#""appInstanceId":"inst-a""#));
    assert!(request.contains(r#""force":true"#));
}

/// 普通 claim/续租的请求体不得带 force（旧 daemon 忽略也无妨，但续租绝不能变成抢占）。
#[test]
fn normal_claim_never_sends_force_flag() {
    let response = http_json_response(
        "200 OK",
        r#"{"sessionId":"s1","owner":"inst-a","granted":true}"#,
    );
    let (addr, rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(client.claim_session("s1", None).expect("claim"));
    let request = rx.recv().expect("captured request");
    assert!(!request.contains("force"), "{request}");
}

/// 旧 daemon 忽略 force、按普通 claim 回 409：必须明确报不支持，不能静默返回 false/true。
#[test]
fn force_claim_conflict_means_daemon_lacks_force_support() {
    let response = http_json_response(
        "409 Conflict",
        r#"{"code":"SESSION_CLAIMED","owner":"inst-b"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    let error = client
        .force_claim_session("s1")
        .expect_err("legacy daemon must surface an explicit error");
    assert_eq!(error.code(), Some(FORCE_CLAIM_UNSUPPORTED));
}

#[test]
fn force_claim_returns_false_for_missing_session() {
    let response = http_json_response(
        "404 Not Found",
        r#"{"code":"SESSION_NOT_FOUND","message":"gone"}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(!client.force_claim_session("s1").expect("force claim"));
}

/// 旧 daemon 在对侧租约已过期时按普通 claim 批准：写权限真的拿到了，照常成功。
#[test]
fn force_claim_accepts_legacy_grant_without_forced_marker() {
    let response = http_json_response(
        "200 OK",
        r#"{"sessionId":"s1","owner":"inst-a","granted":true}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_instance_id("inst-a")
        .with_timeout(Duration::from_secs(1));

    assert!(client.force_claim_session("s1").expect("force claim"));
}

#[test]
fn app_instance_id_is_stable_within_process() {
    assert_eq!(app_instance_id(), app_instance_id());
    assert!(app_instance_id().starts_with("app-"));
}

#[test]
fn status_sends_bearer_token_and_parses_response() {
    let body = r#"{"status":"ok","version":"0.1.0","pid":7,"addr":"127.0.0.1:1","startedAt":10,"sessionCount":0}"#;
    let response = http_json_response("200 OK", body);
    let (addr, rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let status = client.status().expect("daemon status");

    assert_eq!(status.status, "ok");
    assert_eq!(status.pid, 7);
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("GET /api/daemon/status HTTP/1.1"));
    assert!(request.contains("Authorization: Bearer secret"));
}

#[test]
fn idle_shutdown_uses_a_separate_authenticated_route_and_requires_explicit_acceptance() {
    for (status, body, expected) in [
        ("200 OK", r#"{"accepted":true}"#, Some(true)),
        ("200 OK", r#"{"accepted":false}"#, Some(false)),
        ("200 OK", "{}", None),
        ("404 Not Found", "{}", None),
    ] {
        let (addr, rx) = spawn_response_server(http_json_response(status, body));
        let client =
            TerminalDaemonClient::new(addr.to_string(), "secret").with_instance_id("desktop-a");
        assert_eq!(client.shutdown_if_idle().ok(), expected);
        let request = rx.recv().unwrap();
        assert!(request.starts_with("POST /api/daemon/shutdown-if-idle HTTP/1.1"));
        assert!(request.contains("Authorization: Bearer secret"));
        assert!(request.contains("X-CC-Panes-Instance: desktop-a"));
    }
}

#[test]
fn health_does_not_send_bearer_token() {
    let response = http_json_response("200 OK", r#"{"status":"ok"}"#);
    let (addr, rx) = spawn_response_server(response.to_string());
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    client.health().expect("daemon health");

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("GET /api/health HTTP/1.1"));
    assert!(!request.contains("Authorization: Bearer"));
}

#[test]
fn non_success_status_returns_error() {
    let response =
        "HTTP/1.1 401 Unauthorized\r\nContent-Length: 24\r\n\r\n{\"code\":\"UNAUTHORIZED\"}";
    let result: AppResult<TerminalDaemonStatus> = parse_json_response(response);

    assert!(result.is_err());
    assert!(result.unwrap_err().to_string().contains("HTTP 401"));
}

#[test]
fn stale_daemon_hint_only_fires_on_unknown_variant_422() {
    let body = r#"{"error":"Failed to deserialize the JSON body into the target type: cliTool: unknown variant `deepseek`"}"#;
    let hint = stale_daemon_hint(422, body).expect("422 + unknown variant should hint");
    assert!(hint.contains("daemon 二进制过旧"));
    // 修复指引按构建环境分叉；测试跑在 debug 下走重建分支
    #[cfg(debug_assertions)]
    assert!(hint.contains("cargo build -p cc-panes-daemon"));
    #[cfg(not(debug_assertions))]
    assert!(hint.contains("重新安装"));

    // 非 CLI 的枚举同样命中——这是有意的，成因与修复动作完全一致
    assert!(
        stale_daemon_hint(422, r#"{"error":"runtimeKind: unknown variant `podman`"}"#).is_some()
    );

    // 其它 422（字段缺失等）不该被误报成二进制过旧
    assert!(stale_daemon_hint(422, r#"{"error":"missing field `cols`"}"#).is_none());
    // 其它状态码即使含同样文本也不命中
    assert!(stale_daemon_hint(400, body).is_none());
}

#[test]
fn daemon_http_error_surfaces_stale_binary_code() {
    let error = daemon_http_error(
        422,
        r#"{"error":"cliTool: unknown variant `deepseek`, expected one of ..."#,
    );
    assert!(error.to_string().contains("daemon 二进制过旧"));
}

#[test]
fn create_session_posts_json_body_and_parses_session_id() {
    let response = http_json_response("201 Created", r#"{"sessionId":"session-1"}"#);
    let (addr, rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let session_id = client
        .create_session(test_create_request())
        .expect("create session");

    assert_eq!(session_id, "session-1");
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions HTTP/1.1"));
    assert!(request.contains("Authorization: Bearer secret"));
    assert!(request.contains("Content-Type: application/json"));
    assert!(request.contains(r#""projectPath":"/repo""#));
    assert!(request.contains(r#""initialPrompt":"inspect""#));
}

#[test]
fn create_session_body_carries_app_resource_dir_only_when_known() {
    let without = create_session_body(&test_create_request(), None).unwrap();
    assert!(!without.contains("sidecarResourceDir"));
    let with = create_session_body(
        &test_create_request(),
        Some(std::path::PathBuf::from(
            "/Applications/CC-Panes.app/Contents/Resources",
        )),
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&with).unwrap();
    assert_eq!(
        value["sidecarResourceDir"],
        "/Applications/CC-Panes.app/Contents/Resources"
    );
    assert_eq!(value["projectPath"], "/repo");
}

/// device / daemon 客户端发出的创建请求体带上 `extraMcpServers`（Mac → 远程设备）。
#[test]
fn create_session_body_carries_extra_mcp_servers() {
    let mut request = test_create_request();
    request
        .extra_mcp_servers
        .push(crate::models::ExtraMcpServer {
            name: "ccpanes-mac".to_string(),
            url: "http://192.168.1.2:4000/mcp".to_string(),
            headers: std::collections::BTreeMap::from([(
                "Authorization".to_string(),
                "Bearer mac-token".to_string(),
            )]),
        });
    let body = create_session_body(&request, None).unwrap();
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["extraMcpServers"][0]["name"], "ccpanes-mac");
    assert_eq!(
        value["extraMcpServers"][0]["headers"]["Authorization"],
        "Bearer mac-token"
    );
    let without = create_session_body(&test_create_request(), None).unwrap();
    assert!(!without.contains("extraMcpServers"));
}

#[test]
fn create_session_reports_daemon_reuse_of_a_replacement_session() {
    let response = http_json_response(
        "201 Created",
        r#"{"sessionId":"replacement-1","reusedExisting":true}"#,
    );
    let (addr, _rx) = spawn_response_server(response);
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let mut request = test_create_request();
    request.expected_saved_session_id = Some("missing-session".to_string());

    let outcome = client
        .create_session_with_outcome(request)
        .expect("create session outcome");

    assert_eq!(outcome.session_id, "replacement-1");
    assert!(outcome.reused_existing);
}

#[test]
fn create_session_distinguishes_missing_and_explicit_null_resolved_model() {
    let mut request = test_create_request();
    request.model_id = Some("requested-model".to_string());
    let response = http_json_response("201 Created", r#"{"sessionId":"legacy"}"#);
    let (addr, _) = spawn_response_server(response);
    let legacy = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_secs(1))
        .create_session_with_outcome(request.clone())
        .expect("legacy response");
    assert_eq!(legacy.resolved_model_id.as_deref(), Some("requested-model"));

    let response = http_json_response(
        "201 Created",
        r#"{"sessionId":"native","resolvedModelId":null}"#,
    );
    let (addr, _) = spawn_response_server(response);
    let native = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_secs(1))
        .create_session_with_outcome(request)
        .expect("explicit null response");
    assert_eq!(native.resolved_model_id, None);
}

#[test]
fn create_session_parses_resolved_account_and_tolerates_older_daemons() {
    let mut request = test_create_request();
    request.provider_account_id = Some("requested-account".to_string());
    let response = http_json_response("201 Created", r#"{"sessionId":"legacy"}"#);
    let (addr, _) = spawn_response_server(response);
    let legacy = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_secs(1))
        .create_session_with_outcome(request.clone())
        .expect("legacy response");
    assert_eq!(legacy.resolved_account_id, None);
    assert_eq!(legacy.resolved_provider_id, None);

    let response = http_json_response(
        "201 Created",
        r#"{"sessionId":"current","resolvedAccountId":"work","resolvedProviderId":"provider-a"}"#,
    );
    let (addr, _) = spawn_response_server(response);
    let current = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_secs(1))
        .create_session_with_outcome(request)
        .expect("current response");
    assert_eq!(current.resolved_account_id.as_deref(), Some("work"));
    assert_eq!(current.resolved_provider_id.as_deref(), Some("provider-a"));
}

/// daemon 托管的终端：适配器的启动提示（请求的模型 / 推理强度没有原样生效等）随创建结果回来。
#[test]
fn create_session_carries_launch_warnings_and_tolerates_older_daemons() {
    let request = test_create_request();
    let response = http_json_response("201 Created", r#"{"sessionId":"legacy"}"#);
    let (addr, _) = spawn_response_server(response);
    let legacy = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_secs(1))
        .create_session_with_outcome(request.clone())
        .expect("legacy response");
    assert!(legacy.launch_warnings.is_empty());

    let response = http_json_response(
        "201 Created",
        r#"{"sessionId":"current","launchWarnings":["effort downgraded"]}"#,
    );
    let (addr, _) = spawn_response_server(response);
    let current = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_secs(1))
        .create_session_with_outcome(request)
        .expect("current response");
    assert_eq!(current.launch_warnings, vec!["effort downgraded"]);
}

#[test]
fn create_session_survives_slow_daemon_response() {
    let response = http_json_response("201 Created", r#"{"sessionId":"session-slow"}"#);
    let (addr, _rx) = spawn_response_server_with_delay(response, Duration::from_millis(600));
    // 短超时 200ms 但 create 走独立的 5s 长超时，慢响应不该被掐断
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_millis(200))
        .with_create_timeout(Duration::from_secs(5));

    let session_id = client
        .create_session(test_create_request())
        .expect("create session survives slow response");

    assert_eq!(session_id, "session-slow");
}

#[test]
fn kill_survives_slow_daemon_response() {
    let response = empty_response("204 No Content");
    let (addr, _rx) = spawn_response_server_with_delay(response, Duration::from_millis(600));
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_millis(200))
        .with_kill_timeout(Duration::from_secs(5));

    client
        .kill_session("session-1")
        .expect("kill survives slow response");
}

#[test]
fn health_still_times_out_fast() {
    let response = http_json_response("200 OK", r#"{"status":"ok"}"#);
    let (addr, _rx) = spawn_response_server_with_delay(response, Duration::from_millis(600));
    // health 走短超时：慢 daemon 必须 fail-fast，不能被 create 的长超时污染
    let client = TerminalDaemonClient::new(addr.to_string(), "secret")
        .with_timeout(Duration::from_millis(200))
        .with_create_timeout(Duration::from_secs(5));

    assert!(client.health().is_err());
}

#[test]
fn write_submit_resize_and_kill_use_rest_paths() {
    type RestCase = (
        Box<dyn FnOnce(TerminalDaemonClient) -> AppResult<()>>,
        &'static str,
        &'static str,
    );
    let cases: Vec<RestCase> = vec![
        (
            Box::new(|client| client.write_session("session A", "abc")),
            "POST /api/sessions/session%20A/write HTTP/1.1",
            r#""data":"abc""#,
        ),
        (
            Box::new(|client| client.submit_text_to_session("session-1", "run")),
            "POST /api/sessions/session-1/submit HTTP/1.1",
            r#""text":"run""#,
        ),
        (
            Box::new(|client| client.resize_session("session-1", 120, 32)),
            "POST /api/sessions/session-1/resize HTTP/1.1",
            r#""cols":120"#,
        ),
        (
            Box::new(|client| client.kill_session("session-1")),
            "DELETE /api/sessions/session-1?reason=unknown HTTP/1.1",
            "",
        ),
        (
            Box::new(|client| {
                client.kill_session_with_reason("session-1", KillReason::OrphanReclaim)
            }),
            "DELETE /api/sessions/session-1?reason=orphan-reclaim HTTP/1.1",
            "",
        ),
    ];

    for (operation, expected_start, expected_body) in cases {
        let (addr, rx) = spawn_response_server(empty_response("204 No Content"));
        let client = TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1));

        operation(client).expect("operation");

        let request = rx.recv().expect("captured request");
        assert!(request.starts_with(expected_start), "{request}");
        assert!(request.contains("Authorization: Bearer secret"));
        if !expected_body.is_empty() {
            assert!(request.contains(expected_body), "{request}");
        }
    }
}

#[test]
fn list_status_output_and_snapshot_parse_terminal_payloads() {
    let status_body =
        r#"[{"sessionId":"session-1","status":"idle","lastOutputAt":10,"pid":42,"updatedAt":20}]"#;
    let (addr, _) = spawn_response_server(http_json_response("200 OK", status_body));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let sessions = client.list_sessions().expect("list sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].status, SessionStatus::Idle);

    let status_body = r#"{"sessionId":"session-1","status":"exited","lastOutputAt":10,"pid":42,"exitCode":7,"updatedAt":20}"#;
    let (addr, _) = spawn_response_server(http_json_response("200 OK", status_body));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let status = client
        .get_session_status("session-1")
        .expect("session status")
        .expect("status exists");
    assert_eq!(status.status, SessionStatus::Exited);
    assert_eq!(status.exit_code, Some(7));

    let output_body = r#"{"sessionId":"session-1","lines":["ready"]}"#;
    let (addr, rx) = spawn_response_server(http_json_response("200 OK", output_body));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let output = client
        .get_session_output("session-1", 50)
        .expect("session output");
    assert_eq!(output.lines, vec!["ready"]);
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("GET /api/sessions/session-1/output?lines=50 HTTP/1.1"));

    let snapshot_body = r#"{"data":"\u001b[2J","bufferMode":"normal"}"#;
    let (addr, _) = spawn_response_server(http_json_response("200 OK", snapshot_body));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let snapshot = client
        .get_session_replay_snapshot("session-1")
        .expect("snapshot")
        .expect("some snapshot");
    assert_eq!(snapshot.buffer_mode, TerminalBufferMode::Normal);
}

#[test]
fn issue64_output_retention_proof_round_trips_daemon_transport() {
    let body = r#"{"sessionId":"retained","lines":["final"],"exited":true,"retained":true}"#;
    let (addr, _rx) = spawn_response_server(http_json_response("200 OK", body));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "fixture").with_timeout(Duration::from_secs(1));
    let output = client.get_session_output("retained", 1).unwrap();
    assert_eq!((output.exited, output.retained), (Some(true), Some(true)));
    assert_eq!(output.lines, ["final"]);
}

#[test]
fn find_session_id_by_launch_id_parses_and_maps_404_to_none() {
    // 命中：返回 sessionId。
    let (addr, rx) =
        spawn_response_server(http_json_response("200 OK", r#"{"sessionId":"sess-9"}"#));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let found = client
        .find_session_id_by_launch_id("launch-9")
        .expect("lookup");
    assert_eq!(found, Some("sess-9".to_string()));
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("GET /api/sessions-by-launch/launch-9 HTTP/1.1"));
    assert!(request.contains("Authorization: Bearer secret"));

    // 未命中：404 → None，非错误。
    let (addr, _) = spawn_response_server(http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND"}"#,
    ));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    assert_eq!(
        client
            .find_session_id_by_launch_id("missing")
            .expect("lookup"),
        None
    );

    // 空 launch_id 直接 None，不发请求。
    let client = TerminalDaemonClient::new("127.0.0.1:1", "secret");
    assert_eq!(
        client.find_session_id_by_launch_id("  ").expect("lookup"),
        None
    );
}

#[test]
fn apply_hook_status_posts_status_and_tolerates_404() {
    let (addr, rx) = spawn_response_server(empty_response("204 No Content"));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    client
        .apply_hook_status("sess-1", SessionStatus::ToolRunning)
        .expect("apply status");

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/sess-1/hook-status HTTP/1.1"));
    assert!(request.contains("Authorization: Bearer secret"));
    assert!(request.contains(r#""status":"toolRunning""#));

    // 会话已退出 → 404，仍视作成功（尽力而为）。
    let (addr, _) = spawn_response_server(http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND"}"#,
    ));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    client
        .apply_hook_status("gone", SessionStatus::Idle)
        .expect("404 tolerated");
}

#[test]
fn set_resource_policy_parses_status_and_maps_old_daemon_404_to_unsupported() {
    use crate::models::PolicyOutcomeKind;
    let policy = SessionResourcePolicy {
        lower_priority: true,
        cpu_weight: None,
        eco_qos: true,
        memory_notify_bytes: None,
    };

    // 新 daemon：200 + 状态体
    let (addr, rx) = spawn_response_server(http_json_response(
        "200 OK",
        r#"{"outcome":"degraded","reason":"eco qos: 1/3 processes failed","lowerPriority":true,"ecoQos":true}"#,
    ));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let status = client
        .set_resource_policy("sess-1", &policy)
        .expect("status");
    assert_eq!(status.outcome, PolicyOutcomeKind::Degraded);
    assert_eq!(
        status.reason.as_deref(),
        Some("eco qos: 1/3 processes failed")
    );
    assert!(status.eco_qos);
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/sess-1/resource-policy HTTP/1.1"));
    assert!(request.contains("Authorization: Bearer secret"));
    assert!(request.contains(r#""ecoQos":true"#));

    // 旧 daemon：axum 对未知路由回裸 404 → Unsupported("daemon too old")
    let (addr, _) = spawn_response_server(empty_response("404 Not Found"));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let status = client
        .set_resource_policy("sess-1", &policy)
        .expect("old daemon tolerated");
    assert_eq!(status.outcome, PolicyOutcomeKind::Unsupported);
    assert!(status.reason.as_deref().unwrap().contains("daemon too old"));

    // 新 daemon、会话已退出：结构化 NOT_FOUND
    let (addr, _) = spawn_response_server(http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
    ));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    let status = client
        .set_resource_policy("gone", &policy)
        .expect("404 tolerated");
    assert_eq!(status.outcome, PolicyOutcomeKind::Unsupported);
    assert_eq!(status.reason.as_deref(), Some("session not found"));
}

#[test]
fn clear_job_memory_warning_reads_cleared_flag_and_tolerates_old_daemon() {
    let (addr, rx) = spawn_response_server(http_json_response("200 OK", r#"{"cleared":true}"#));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    assert!(client.clear_job_memory_warning("sess-1").expect("cleared"));
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/sess-1/job-memory-warning/clear HTTP/1.1"));
    assert!(request.contains("Authorization: Bearer secret"));

    // 旧 daemon：裸 404 → Ok(false)，不报错。
    let (addr, _) = spawn_response_server(empty_response("404 Not Found"));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));
    assert!(!client
        .clear_job_memory_warning("sess-1")
        .expect("old daemon tolerated"));
}
#[test]
fn missing_snapshot_maps_to_none() {
    let (addr, _) = spawn_response_server(http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
    ));
    let client =
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1));

    let snapshot = client
        .get_session_replay_snapshot("missing")
        .expect("snapshot result");

    assert!(snapshot.is_none());
}
