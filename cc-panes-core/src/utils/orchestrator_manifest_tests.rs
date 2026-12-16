use super::*;

#[test]
fn bridge_endpoint_prefers_the_bridge_token() {
    let manifest = serde_json::json!({
        "mcpServers": {"ccpanes": {"url": "http://127.0.0.1:47821/mcp",
            "headers": {"Authorization": "Bearer session"}}},
        "bridge": {"token": "bridge"}
    });
    assert_eq!(
        parse_bridge_endpoint(&manifest.to_string()),
        Some((47821, "bridge".to_string()))
    );
    let mut legacy = manifest.clone();
    legacy.as_object_mut().unwrap().remove("bridge");
    assert_eq!(
        parse_bridge_endpoint(&legacy.to_string()),
        Some((47821, "session".to_string()))
    );
    let mut stopped = manifest;
    stopped["lifecycle"] = "stopped".into();
    assert_eq!(parse_bridge_endpoint(&stopped.to_string()), None);
}

#[test]
fn health_probe_rejects_stale_identity_and_incidental_ok_text() {
    let response = |body: &str| format!("HTTP/1.0 200 OK\r\n\r\n{body}");
    assert!(!health_matches_manifest(
        &response(r#"{"status":"failed","hint":"ok"}"#),
        None
    ));
    assert!(health_matches_manifest(
        &response(r#"{"status":"ok"}"#),
        None
    ));
    let manifest = serde_json::json!({"pid":7,"startedAt":10});
    assert!(!health_matches_manifest(
        &response(r#"{"status":"ok"}"#),
        Some(&manifest)
    ));
    assert!(!health_matches_manifest(
        &response(r#"{"status":"ok","service":"cc-panes-orchestrator","pid":7,"startedAt":11}"#),
        Some(&manifest)
    ));
    assert!(health_matches_manifest(
        &response(r#"{"status":"ok","service":"cc-panes-orchestrator","pid":7,"startedAt":10}"#),
        Some(&manifest)
    ));
    assert!(!health_matches_manifest(
        &response(r#"{"status":"ok","service":"other"}"#),
        None
    ));
}

#[test]
fn parse_orchestrator_port_from_url_extracts_port() {
    assert_eq!(
        parse_orchestrator_port_from_url("http://127.0.0.1:61012/mcp?token=abc"),
        Some(61012)
    );
    assert_eq!(
        parse_orchestrator_port_from_url("http://127.0.0.1:8/mcp"),
        Some(8)
    );
    assert_eq!(
        parse_orchestrator_port_from_url("http://127.0.0.1/mcp"),
        None
    );
    assert_eq!(
        parse_orchestrator_port_from_url("http://127.0.0.1:61012/other?token=abc"),
        None
    );
    assert_eq!(parse_orchestrator_port_from_url("not-a-url"), None);
}

#[test]
fn parse_endpoint_reuses_port_and_token() {
    let content = r#"{"mcpServers":{"ccpanes":{"type":"http",
            "url":"http://127.0.0.1:61012/mcp?token=deadbeef",
            "headers":{"Authorization":"Bearer deadbeef"}}}}"#;
    assert_eq!(
        parse_endpoint(content),
        Some((61012, "deadbeef".to_string()))
    );
}

/// 原子写：写入中途崩溃只会留下 sibling temp 文件，manifest 本身要么是旧的完整内容，
/// 要么是新的完整内容，绝不出现截断导致 read_endpoint 返回 None。
#[test]
fn atomic_write_never_leaves_truncated_manifest() {
    use crate::utils::atomic_file::write_atomic;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(ORCHESTRATOR_MANIFEST_FILE);
    let manifest = |port: u16, token: &str| {
        format!(
            r#"{{"mcpServers":{{"ccpanes":{{"type":"http",
                "url":"http://127.0.0.1:{port}/mcp?token={token}",
                "headers":{{"Authorization":"Bearer {token}"}}}}}}}}"#
        )
    };

    write_atomic(&path, manifest(ORCHESTRATOR_FIXED_PORT, "tok1")).unwrap();
    assert_eq!(
        read_endpoint(dir.path()),
        Some((ORCHESTRATOR_FIXED_PORT, "tok1".to_string()))
    );

    // 模拟上一次写入中途崩溃残留的 temp 文件：不影响 manifest 可读性
    std::fs::write(dir.path().join(".tmp-crashed"), "{trunca").unwrap();
    write_atomic(&path, manifest(47900, "tok2")).unwrap();
    assert_eq!(read_endpoint(dir.path()), Some((47900, "tok2".to_string())));
}

#[test]
fn fixed_port_differs_between_dev_and_release() {
    // dev/release 必须错开，否则用户机器上两个实例并行时会互抢端口
    assert_eq!(
        ORCHESTRATOR_FIXED_PORT,
        if cfg!(debug_assertions) { 47822 } else { 47821 }
    );
    // 必须在 Windows ephemeral 范围之外
    const {
        assert!(ORCHESTRATOR_FIXED_PORT < 49152);
        assert!(ORCHESTRATOR_FIXED_PORT >= 1024);
    }
}

#[test]
fn resolve_orchestrator_port_defaults_to_fixed() {
    assert_eq!(resolve_orchestrator_port(None), Ok(ORCHESTRATOR_FIXED_PORT));
    assert_eq!(
        resolve_orchestrator_port(Some("  ")),
        Ok(ORCHESTRATOR_FIXED_PORT)
    );
}

#[test]
fn resolve_orchestrator_port_accepts_explicit_value() {
    assert_eq!(resolve_orchestrator_port(Some("47900")), Ok(47900));
    assert_eq!(resolve_orchestrator_port(Some(" 8123 ")), Ok(8123));
}

#[test]
fn resolve_orchestrator_port_rejects_zero_and_garbage() {
    assert!(resolve_orchestrator_port(Some("0")).is_err());
    assert!(resolve_orchestrator_port(Some("abc")).is_err());
    assert!(resolve_orchestrator_port(Some("70000")).is_err());
    assert!(resolve_orchestrator_port(Some("-1")).is_err());
}

#[test]
fn parse_endpoint_rejects_malformed() {
    assert_eq!(parse_endpoint("{}"), None);
    assert_eq!(parse_endpoint("not json"), None);
    let no_auth = r#"{"mcpServers":{"ccpanes":{"url":"http://127.0.0.1:61012/mcp"}}}"#;
    assert_eq!(parse_endpoint(no_auth), None);
    let no_port = r#"{"mcpServers":{"ccpanes":{"url":"http://127.0.0.1/mcp","headers":{"Authorization":"Bearer token"}}}}"#;
    assert_eq!(parse_endpoint(no_port), None);
}
