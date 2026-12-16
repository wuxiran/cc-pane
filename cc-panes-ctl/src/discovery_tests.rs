use super::*;

fn spawn_health_server(body: String) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut request = [0_u8; 1024];
        let _ = stream.read(&mut request).expect("read request");
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(response.as_bytes()).expect("response");
    });
    (format!("http://{addr}"), handle)
}

#[test]
fn parses_legacy_manifest_without_identity_for_hook_compatibility() {
    let content = r#"{"mcpServers":{"ccpanes":{"type":"http","url":"http://127.0.0.1:61012/mcp?token=deadbeef","headers":{"Authorization":"Bearer deadbeef"}}}}"#;
    assert_eq!(
        parse_manifest(content),
        Some(("http://127.0.0.1:61012".to_string(), "deadbeef".to_string()))
    );
}

#[test]
fn falls_back_to_decoded_token_query_when_no_header() {
    let content = r#"{"mcpServers":{"ccpanes":{"url":"http://127.0.0.1:5/mcp?token=a%20b"}}}"#;
    assert_eq!(
        parse_manifest(content),
        Some(("http://127.0.0.1:5".to_string(), "a b".to_string()))
    );
}

#[test]
fn rejects_malformed_or_missing_manifest() {
    assert_eq!(parse_manifest("{}"), None);
    assert_eq!(parse_manifest("not json"), None);
    let no_token = r#"{"mcpServers":{"ccpanes":{"url":"http://127.0.0.1:5/mcp"}}}"#;
    assert_eq!(parse_manifest(no_token), None);
}

#[test]
fn discovers_orchestrator_only_after_identity_matches_manifest() {
    let pid = 42;
    let started_at = 100;
    let body = serde_json::json!({
        "status": "ok",
        "service": ORCHESTRATOR_SERVICE,
        "pid": pid,
        "startedAt": started_at,
    })
    .to_string();
    let (base_url, handle) = spawn_health_server(body);
    let dir = tempfile::tempdir().expect("tempdir");
    let mcp_url = format!("{base_url}/mcp?token=secret");
    std::fs::write(
        dir.path().join(ORCHESTRATOR_MANIFEST_FILE),
        serde_json::json!({
            "service": ORCHESTRATOR_SERVICE,
            "pid": pid,
            "startedAt": started_at,
            "mcpServers": {
                "ccpanes": {
                    "url": mcp_url,
                    "headers": { "Authorization": "Bearer secret" }
                }
            }
        })
        .to_string(),
    )
    .expect("manifest");

    let endpoint = discover_orchestrator_endpoint(dir.path()).expect("discover");
    handle.join().expect("server");
    assert_eq!(endpoint.base_url, base_url);
    assert_eq!(endpoint.pid, pid);
}

#[test]
fn strict_identity_rejects_wrong_service_or_generation() {
    let endpoint = ServiceEndpoint {
        kind: ServiceKind::Daemon,
        base_url: "http://127.0.0.1:1".to_string(),
        token: "secret".to_string(),
        pid: 42,
        started_at: 100,
        data_dir: PathBuf::from("/tmp/test"),
        identity: IdentityConfidence::Verified,
    };
    let wrong_service = HealthIdentity {
        status: "ok".to_string(),
        service: Some(ORCHESTRATOR_SERVICE.to_string()),
        pid: Some(42),
        started_at: Some(100),
    };
    assert!(validate_identity(&endpoint, &wrong_service).is_err());
    let stale = HealthIdentity {
        status: "ok".to_string(),
        service: Some(DAEMON_SERVICE.to_string()),
        pid: Some(42),
        started_at: Some(99),
    };
    assert!(validate_identity(&endpoint, &stale).is_err());
}

fn daemon_endpoint_fixture() -> ServiceEndpoint {
    ServiceEndpoint {
        kind: ServiceKind::Daemon,
        base_url: "http://127.0.0.1:1".to_string(),
        token: "secret".to_string(),
        pid: 42,
        started_at: 100,
        data_dir: PathBuf::from("/tmp/test"),
        identity: IdentityConfidence::Verified,
    }
}

#[test]
fn full_identity_match_is_verified() {
    let health = HealthIdentity {
        status: "ok".to_string(),
        service: Some(DAEMON_SERVICE.to_string()),
        pid: Some(42),
        started_at: Some(100),
    };
    assert_eq!(
        validate_identity(&daemon_endpoint_fixture(), &health),
        Ok(IdentityConfidence::Verified)
    );
}

/// 旧版 daemon/orchestrator 不上报身份字段：必须降级可用而非硬失败，
/// 否则 ctl 恰好在版本错配（最需要兜底）的时段完全不可用。
#[test]
fn missing_identity_fields_degrade_to_legacy() {
    let health = HealthIdentity {
        status: "ok".to_string(),
        service: None,
        pid: None,
        started_at: None,
    };
    assert_eq!(
        validate_identity(&daemon_endpoint_fixture(), &health),
        Ok(IdentityConfidence::Legacy)
    );
}

/// 旧版 health 的原始响应体（只有 status）必须能反序列化。
#[test]
fn legacy_health_body_parses() {
    let health: HealthIdentity =
        serde_json::from_str(r#"{"status":"ok"}"#).expect("legacy health parses");
    assert_eq!(
        validate_identity(&daemon_endpoint_fixture(), &health),
        Ok(IdentityConfidence::Legacy)
    );
}

/// 部分上报但对不上 → 仍然硬失败（真冒充信号）。
#[test]
fn partial_identity_mismatch_still_fails() {
    let health = HealthIdentity {
        status: "ok".to_string(),
        service: None,
        pid: Some(999),
        started_at: None,
    };
    assert!(validate_identity(&daemon_endpoint_fixture(), &health).is_err());
}

#[test]
fn non_ok_status_fails() {
    let health = HealthIdentity {
        status: "degraded".to_string(),
        service: Some(DAEMON_SERVICE.to_string()),
        pid: Some(42),
        started_at: Some(100),
    };
    assert!(validate_identity(&daemon_endpoint_fixture(), &health).is_err());
}

#[test]
fn parses_daemon_manifest_from_runtime_directory() {
    let dir = tempfile::tempdir().expect("tempdir");
    let runtime = dir.path().join("runtime");
    std::fs::create_dir_all(&runtime).expect("runtime");
    std::fs::write(
        runtime.join(DAEMON_MANIFEST_FILE),
        r#"{"addr":"127.0.0.1:9","token":"secret","pid":42,"startedAt":100}"#,
    )
    .expect("manifest");
    let content = std::fs::read_to_string(runtime.join(DAEMON_MANIFEST_FILE)).expect("read");
    let manifest: DaemonManifest = serde_json::from_str(&content).expect("parse");
    assert_eq!(manifest.addr, "127.0.0.1:9");
    assert_eq!(manifest.started_at, 100);
}

#[test]
fn selects_reachable_manifest_over_newer_unreachable_manifest() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let reachable = EndpointCandidate {
        base_url: format!("http://127.0.0.1:{port}"),
        token: "reachable".to_string(),
        modified: SystemTime::UNIX_EPOCH,
    };
    let unreachable = EndpointCandidate {
        base_url: "http://127.0.0.1:9".to_string(),
        token: "newer".to_string(),
        modified: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    };
    assert_eq!(
        select_manifest_endpoint(vec![unreachable, reachable]),
        Some((format!("http://127.0.0.1:{port}"), "reachable".to_string()))
    );
}

#[test]
fn selects_newest_manifest_when_none_reachable_outside_wsl() {
    if running_in_wsl() {
        return;
    }
    let old = EndpointCandidate {
        base_url: "http://127.0.0.1:9".to_string(),
        token: "old".to_string(),
        modified: SystemTime::UNIX_EPOCH,
    };
    let new = EndpointCandidate {
        base_url: "http://127.0.0.1:10".to_string(),
        token: "new".to_string(),
        modified: SystemTime::UNIX_EPOCH + Duration::from_secs(60),
    };
    assert_eq!(
        select_manifest_endpoint(vec![old, new]),
        Some(("http://127.0.0.1:10".to_string(), "new".to_string()))
    );
}

#[test]
fn rewrites_loopback_base_url_host() {
    assert_eq!(
        rewrite_base_url_host("http://127.0.0.1:61012", "172.20.16.1"),
        Some("http://172.20.16.1:61012".to_string())
    );
}
