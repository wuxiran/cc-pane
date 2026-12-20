use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use cc_cli_adapters::CliToolRegistry;

use crate::models::{CliTool, TerminalBufferMode};
use crate::services::terminal_service::SessionStatus;
use crate::services::{
    ProjectCliHooksService, ProviderService, SettingsService, SshCredentialService, TerminalService,
};
use crate::utils::AppPaths;

use super::*;

fn http_json_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    )
}

fn spawn_response_server(response: String) -> (SocketAddr, mpsc::Receiver<String>) {
    spawn_response_sequence(vec![response])
}

fn spawn_response_sequence(responses: Vec<String>) -> (SocketAddr, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let addr = listener.local_addr().expect("local addr");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut request_bytes = Vec::new();
            let mut chunk = [0_u8; 1024];
            loop {
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    break;
                }
                request_bytes.extend_from_slice(&chunk[..n]);
                if request_bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(request_bytes).expect("utf8 request");
            tx.send(request).ok();
            // 本服务每个响应后都关连接，必须如实声明 `Connection: close`：
            // 否则客户端会把连接放回 keep-alive 池，下一个非 GET 请求撞上已关闭的
            // 连接后按设计不重放，服务线程则永远卡在 accept。
            let response = if response.to_ascii_lowercase().contains("\r\nconnection:") {
                response
            } else {
                response.replacen("\r\n", "\r\nConnection: close\r\n", 1)
            };
            stream
                .write_all(response.as_bytes())
                .expect("write response");
        }
    });
    (addr, rx)
}

fn backend_for(addr: SocketAddr) -> DaemonTerminalBackend {
    DaemonTerminalBackend::new(
        TerminalDaemonClient::new(addr.to_string(), "secret").with_timeout(Duration::from_secs(1)),
    )
}

#[test]
fn force_adopt_replaces_lease_so_stale_renewal_verdict_cannot_drop_it() {
    let (addr, requests) = spawn_response_server(http_json_response(
        "200 OK",
        r#"{"sessionId":"s1","owner":"me","granted":true,"forced":true,"previousOwner":"other"}"#,
    ));
    let backend = backend_for(addr);
    backend.remember_owned("s1");
    // 续租线程本轮拿着的旧租约快照，其 claim 请求在途。
    let stale = backend
        .owned_sessions
        .lock()
        .unwrap()
        .get("s1")
        .cloned()
        .unwrap();

    assert!(backend.force_adopt_session("s1").expect("force adopt"));
    assert!(requests.recv().unwrap().contains(r#""force":true"#));
    let fresh = backend
        .owned_sessions
        .lock()
        .unwrap()
        .get("s1")
        .cloned()
        .unwrap();
    assert!(
        !Arc::ptr_eq(&stale, &fresh),
        "force adopt must swap in a new lease"
    );

    // 旧租约的 409 裁决（抢回之前做出的）回来了：不得摘掉新租约，也不得上报丢租。
    assert!(!remove_lost_lease(&backend.owned_sessions, "s1", &stale));
    assert!(backend
        .owned_sessions
        .lock()
        .unwrap()
        .get("s1")
        .is_some_and(|current| Arc::ptr_eq(current, &fresh)));
}

fn current_lease(backend: &DaemonTerminalBackend, id: &str) -> Arc<OwnedSessionLease> {
    backend
        .owned_sessions
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .unwrap()
}

/// 回归：会话退出/被回收后续租拿到 `SESSION_NOT_FOUND`，不是丢租。
/// 以前它和 409 一样走 `report_claim_lost`，单实例用户在死会话上看到
/// 「写权限由另一个 CC-Panes 实例持有」（自己抢自己）。
#[test]
fn renewal_of_vanished_session_drops_lease_without_reporting_claim_lost() {
    let backend = backend_for("127.0.0.1:9".parse().unwrap());
    backend.remember_owned("gone");
    let lease = current_lease(&backend, "gone");

    assert!(!settle_renewal(
        &backend.owned_sessions,
        "gone",
        &lease,
        &Ok(ClaimOutcome::SessionGone),
    ));
    assert!(backend.owned_sessions.lock().unwrap().is_empty());
}

#[test]
fn renewal_rejected_by_other_instance_reports_claim_lost() {
    let backend = backend_for("127.0.0.1:9".parse().unwrap());
    backend.remember_owned("s1");
    let lease = current_lease(&backend, "s1");

    assert!(settle_renewal(
        &backend.owned_sessions,
        "s1",
        &lease,
        &Ok(ClaimOutcome::HeldByOther),
    ));
    assert!(backend.owned_sessions.lock().unwrap().is_empty());
}

#[test]
fn renewal_granted_or_failed_keeps_lease() {
    let backend = backend_for("127.0.0.1:9".parse().unwrap());
    backend.remember_owned("s1");
    let lease = current_lease(&backend, "s1");

    assert!(!settle_renewal(
        &backend.owned_sessions,
        "s1",
        &lease,
        &Ok(ClaimOutcome::Granted),
    ));
    assert!(!settle_renewal(
        &backend.owned_sessions,
        "s1",
        &lease,
        &Err(AppError::from("daemon unreachable")),
    ));
    assert!(backend.owned_sessions.lock().unwrap().contains_key("s1"));
}

#[test]
fn renewal_verdict_for_current_lease_still_drops_it() {
    let backend = backend_for("127.0.0.1:9".parse().unwrap());
    backend.remember_owned("s1");
    let current = backend
        .owned_sessions
        .lock()
        .unwrap()
        .get("s1")
        .cloned()
        .unwrap();
    assert!(remove_lost_lease(&backend.owned_sessions, "s1", &current));
    assert!(backend.owned_sessions.lock().unwrap().is_empty());
    // 已移除后重复裁决是 no-op。
    assert!(!remove_lost_lease(&backend.owned_sessions, "s1", &current));
}

#[test]
fn daemon_shutdown_releases_only_locally_owned_claims_without_listing_or_killing() {
    let (addr, requests) = spawn_response_sequence(vec![
        http_json_response("200 OK", "{}"),
        http_json_response("200 OK", "{}"),
    ]);
    let backend = backend_for(addr);
    backend.remember_owned("web-first");
    backend.remember_owned("web-second");

    backend.release_owned_sessions().expect("release claims");
    assert!(backend.owned_sessions.lock().unwrap().is_empty());
    // A repeated shutdown must not issue requests for released or foreign sessions.
    backend
        .release_owned_sessions()
        .expect("idempotent release");
    let mut request_lines = requests
        .iter()
        .map(|request| request.lines().next().unwrap().to_owned())
        .collect::<Vec<_>>();
    request_lines.sort();
    assert_eq!(
        request_lines,
        [
            "DELETE /api/sessions/web-first/claim HTTP/1.1",
            "DELETE /api/sessions/web-second/claim HTTP/1.1",
        ]
    );
}

#[test]
fn redact_gateway_planner_refuses_create_on_old_daemon() {
    // 旧 daemon 没有预检路由（404）：必须在发创建请求之前拒绝，不能悄悄直连上游。
    let (addr, requests) = spawn_response_sequence(vec![http_json_response("404 Not Found", "{}")]);
    let backend = backend_for(addr).with_redact_gateway_planner(Arc::new(|_| true));

    let error = backend
        .create_session(create_request())
        .expect_err("old daemon must be refused");
    assert_eq!(error.code(), Some("REDACT_GATEWAY_DAEMON_UNSUPPORTED"));
    let requests = requests.iter().collect::<Vec<_>>();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("POST /api/redact-gateway/prepare "));
}

#[test]
fn shared_lease_identity_release_only_drops_local_ownership() {
    // 随附 web 服务共用桌面租约身份：释放不能发 DELETE（会删掉桌面的写租约）。
    let (addr, requests) = spawn_response_sequence(Vec::new());
    let backend = DaemonTerminalBackend::new(
        TerminalDaemonClient::new(addr.to_string(), "secret")
            .with_timeout(Duration::from_secs(1))
            .with_instance_id("desktop-instance"),
    );
    backend.remember_owned("web-first");

    backend.release_session("web-first").expect("release");
    backend.release_session("never-owned").expect("release");
    backend.release_owned_sessions().expect("shutdown release");

    assert!(backend.owned_sessions.lock().unwrap().is_empty());
    assert!(requests.try_recv().is_err(), "no daemon request expected");
}

#[test]
fn daemon_shutdown_release_failure_still_releases_remaining_claims_and_stops_renewal() {
    let (addr, requests) = spawn_response_sequence(vec![
        http_json_response("500 Internal Server Error", "{}"),
        http_json_response("200 OK", "{}"),
    ]);
    let backend = backend_for(addr);
    backend.remember_owned("web-first");
    backend.remember_owned("web-second");

    assert!(backend.release_owned_sessions().is_err());
    assert!(backend.owned_sessions.lock().unwrap().is_empty());
    let requests = requests.iter().collect::<Vec<_>>();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| {
        request.starts_with("DELETE /api/sessions/web-")
            && request.lines().next().unwrap().ends_with("/claim HTTP/1.1")
    }));
}

fn in_process_backend_for_test() -> (
    InProcessTerminalBackend,
    Arc<TerminalService>,
    tempfile::TempDir,
) {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let app_paths = Arc::new(AppPaths::new(Some(
        temp_dir.path().to_string_lossy().to_string(),
    )));
    let cli_registry = Arc::new(CliToolRegistry::new());
    let service = Arc::new(TerminalService::new(
        Arc::new(SettingsService::new_with_config_path(
            app_paths.data_dir().join("config.toml"),
        )),
        Arc::new(ProviderService::new(app_paths.providers_path())),
        app_paths,
        cli_registry.clone(),
        Arc::new(ProjectCliHooksService::new(cli_registry)),
        Arc::new(SshCredentialService::new_memory()),
    ));
    (
        InProcessTerminalBackend::new(service.clone()),
        service,
        temp_dir,
    )
}

#[test]
fn in_process_backend_forwards_shared_mcp_url_override() {
    let (backend, service, _temp_dir) = in_process_backend_for_test();
    let urls = HashMap::from([(
        "wechat".to_string(),
        "http://127.0.0.1:3100/mcp".to_string(),
    )]);

    <InProcessTerminalBackend as TerminalBackend>::set_shared_mcp_url_override(
        &backend,
        Some(urls.clone()),
    );
    assert_eq!(service.shared_mcp_url_override_for_test(), Some(urls));

    <InProcessTerminalBackend as TerminalBackend>::set_shared_mcp_url_override(&backend, None);
    assert_eq!(service.shared_mcp_url_override_for_test(), None);
}

fn daemon_status_response(claims_supported: Option<bool>) -> String {
    let claims_supported = claims_supported
        .map(|value| format!(r#", "claimsSupported":{value}"#))
        .unwrap_or_default();
    http_json_response(
        "200 OK",
        &format!(
            r#"{{"status":"ok","version":"test","pid":1,"addr":"127.0.0.1:0","startedAt":1,"sessionCount":1{claims_supported}}}"#
        ),
    )
}

#[test]
fn daemon_automatic_write_authority_fails_closed_for_legacy_daemon() {
    let (addr, _) = spawn_response_server(daemon_status_response(None));
    let backend = backend_for(addr);
    backend.remember_owned("s1");

    assert_eq!(
        backend
            .automatic_write_authority("s1")
            .expect("authority query"),
        AutomaticWriteAuthority::Unavailable
    );
}

#[test]
fn daemon_automatic_write_authority_requires_local_owned_lease() {
    let (addr, _) = spawn_response_server(daemon_status_response(Some(true)));
    let backend = backend_for(addr);

    assert_eq!(
        backend
            .automatic_write_authority("s1")
            .expect("authority query"),
        AutomaticWriteAuthority::Unavailable
    );
}

#[test]
fn daemon_automatic_write_authority_reports_enforced_owned_lease() {
    let live_session =
        r#"{"sessionId":"s1","status":"idle","lastOutputAt":10,"pid":42,"updatedAt":20}"#;
    let (addr, _) = spawn_response_sequence(vec![
        daemon_status_response(Some(true)),
        http_json_response("200 OK", live_session),
    ]);
    let backend = backend_for(addr);
    backend.remember_owned("s1");

    assert_eq!(
        backend
            .automatic_write_authority("s1")
            .expect("authority query"),
        AutomaticWriteAuthority::EnforcedLease {
            owner_instance_id: backend.client.instance_id().to_string(),
        }
    );
}

#[test]
fn daemon_automatic_write_authority_rejects_exited_session() {
    let exited_session = r#"{"sessionId":"s1","status":"exited","lastOutputAt":10,"pid":42,"exitCode":0,"updatedAt":20}"#;
    let (addr, _) = spawn_response_sequence(vec![
        daemon_status_response(Some(true)),
        http_json_response("200 OK", exited_session),
    ]);
    let backend = backend_for(addr);
    backend.remember_owned("s1");

    assert_eq!(
        backend
            .automatic_write_authority("s1")
            .expect("authority query"),
        AutomaticWriteAuthority::Unavailable
    );
}

fn create_request() -> CreateSessionRequest {
    CreateSessionRequest {
        launch_id: None,
        launch_cwd: None,
        project_path: "/repo".to_string(),
        cols: 120,
        rows: 30,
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
        initial_prompt: None,
        yolo_mode: None,
        adapter_options: None,
        extra_env: Some(std::collections::HashMap::from([(
            "RUNNER_ENV".to_string(),
            "1".to_string(),
        )])),
        ssh: None,
        wsl: None,
        extra_mcp_servers: Vec::new(),
    }
}

#[test]
fn daemon_backend_maps_terminal_operations_to_client() {
    let (addr, rx) =
        spawn_response_server(http_json_response("201 Created", r#"{"sessionId":"s1"}"#));
    let backend = backend_for(addr);

    let session_id = backend.create_session(create_request()).expect("create");

    assert_eq!(session_id, "s1");
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions HTTP/1.1"));
    assert!(request.contains(r#""extraEnv":{"RUNNER_ENV":"1"}"#));

    let (addr, rx) =
        spawn_response_server("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n".to_string());
    let backend = backend_for(addr);

    backend.write("s1", "abc").expect("write");

    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/s1/write HTTP/1.1"));
}

#[test]
fn daemon_backend_maps_status_output_and_snapshot_payloads() {
    let status_body = r#"[{"sessionId":"s1","status":"exited","lastOutputAt":10,"pid":42,"exitCode":7,"updatedAt":20}]"#;
    let (addr, _) = spawn_response_server(http_json_response("200 OK", status_body));
    let backend = backend_for(addr);

    let statuses = backend.get_all_status().expect("statuses");

    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].status, SessionStatus::Exited);
    assert_eq!(statuses[0].exit_code, Some(7));

    let output_body = r#"{"sessionId":"s1","lines":["ready"]}"#;
    let (addr, _) = spawn_response_server(http_json_response("200 OK", output_body));
    let backend = backend_for(addr);

    let output = backend.get_session_output("s1", 20).expect("output");

    assert_eq!(output.session_id, "s1");
    assert_eq!(output.lines, vec!["ready"]);

    let snapshot_body = r#"{"data":"\u001b[2J","bufferMode":"normal"}"#;
    let (addr, _) = spawn_response_server(http_json_response("200 OK", snapshot_body));
    let backend = backend_for(addr);

    let snapshot = backend
        .get_session_replay_snapshot("s1")
        .expect("snapshot")
        .expect("some snapshot");

    assert_eq!(snapshot.buffer_mode, TerminalBufferMode::Normal);
}

#[test]
fn daemon_backend_maps_missing_snapshot_to_none() {
    let (addr, _) = spawn_response_server(http_json_response(
        "404 Not Found",
        r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
    ));
    let backend = backend_for(addr);

    let snapshot = backend
        .get_session_replay_snapshot("missing")
        .expect("result");

    assert!(snapshot.is_none());
}

#[test]
fn daemon_backend_derives_terminal_link_context_from_provenance() {
    let status = r#"{"sessionId":"s1","status":"idle","lastOutputAt":10,"pid":42,"updatedAt":20}"#;
    let provenance = r#"{"sessionId":"s1","daemonGeneration":42,"birthNonce":"birth-1","projectPath":"C:/repo","runtimeKind":"wsl","cliTool":"codex","createdAtMs":100}"#;
    let (addr, rx) = spawn_response_sequence(vec![
        http_json_response("200 OK", status),
        http_json_response("200 OK", provenance),
    ]);
    let backend = backend_for(addr);

    let context = backend
        .terminal_link_context("s1")
        .expect("context query")
        .expect("provenance context");

    assert_eq!(context.project_path, "C:/repo");
    assert_eq!(context.runtime_kind, "wsl");
    assert!(rx
        .recv()
        .expect("status request")
        .starts_with("GET /api/sessions/s1/status HTTP/1.1"));
    assert!(rx
        .recv()
        .expect("provenance request")
        .starts_with("GET /api/sessions/s1/provenance HTTP/1.1"));
}

#[test]
fn daemon_backend_fails_closed_without_provenance() {
    let status = r#"{"sessionId":"s1","status":"idle","lastOutputAt":10,"pid":42,"updatedAt":20}"#;
    let (addr, _) = spawn_response_sequence(vec![
        http_json_response("200 OK", status),
        http_json_response(
            "404 Not Found",
            r#"{"code":"NOT_FOUND","message":"Session not found"}"#,
        ),
    ]);
    let backend = backend_for(addr);

    assert!(backend
        .terminal_link_context("missing")
        .expect("context query")
        .is_none());
}

/// 覆写守卫：trait 默认实现是 `Err("checkpoint not supported")`，
/// 忘了覆写不会编译报错——只会让 daemon 模式下的 checkpoint 恢复静默退化成
/// 「这个后端不支持」，全量重放，无任何报错。两个覆写各钉一条转发证据。
#[test]
fn daemon_backend_forwards_recovery_snapshot_instead_of_defaulting_to_unsupported() {
    let body = r#"{"checkpoint":null,"delta":"TAIL","bufferMode":"normal","endSeq":9,"checkpointEpoch":7}"#;
    let (addr, rx) = spawn_response_server(http_json_response("200 OK", body));
    let backend = backend_for(addr);

    let snapshot = backend
        .get_session_recovery_snapshot("s1")
        .expect("must not fall through to the unsupported default")
        .expect("present snapshot");

    assert_eq!(snapshot.delta, "TAIL");
    assert_eq!(snapshot.end_seq, 9);
    assert!(rx
        .recv()
        .expect("captured request")
        .starts_with("GET /api/sessions/s1/recovery-snapshot HTTP/1.1"));
}

#[test]
fn daemon_backend_forwards_checkpoint_upload_instead_of_defaulting_to_unsupported() {
    let (addr, rx) = spawn_response_server(http_json_response(
        "200 OK",
        r#"{"accepted":true,"anchorSeq":5}"#,
    ));
    let backend = backend_for(addr);

    let outcome = backend
        .store_session_checkpoint(
            "s1",
            TerminalCheckpoint {
                checkpoint_epoch: 7,
                anchor_seq: 5,
                snapshot_ansi: "PHOTO".to_string(),
                buffer_mode: TerminalBufferMode::Normal,
                cols: 80,
                rows: 24,
                checkpointed_at_ms: 1,
            },
        )
        .expect("must not fall through to the unsupported default");

    assert_eq!(outcome, StoreCheckpointOutcome::Accepted { anchor_seq: 5 });
    let request = rx.recv().expect("captured request");
    assert!(request.starts_with("POST /api/sessions/s1/checkpoint HTTP/1.1"));
    assert!(request.contains("\"snapshotAnsi\":\"PHOTO\""));
}

#[test]
fn daemon_backend_fails_closed_for_exited_sessions() {
    let status = r#"{"sessionId":"s1","status":"exited","lastOutputAt":10,"pid":42,"exitCode":0,"updatedAt":20}"#;
    let (addr, rx) = spawn_response_server(http_json_response("200 OK", status));
    let backend = backend_for(addr);

    assert!(backend
        .terminal_link_context("s1")
        .expect("context query")
        .is_none());
    assert!(rx
        .recv()
        .expect("status request")
        .starts_with("GET /api/sessions/s1/status HTTP/1.1"));
}
