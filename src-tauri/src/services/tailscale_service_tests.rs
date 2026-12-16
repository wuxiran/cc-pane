use super::*;

#[test]
fn parses_running_status() {
    let status = parse_tailscale_status(
        r#"{
                "BackendState": "Running",
                "Self": {
                    "DNSName": "my-pc.tailnet-1234.ts.net.",
                    "TailscaleIPs": ["100.64.0.5", "fd7a::1"]
                }
            }"#,
    );
    assert!(status.installed);
    assert_eq!(status.backend_state.as_deref(), Some("Running"));
    assert_eq!(
        status.dns_name.as_deref(),
        Some("my-pc.tailnet-1234.ts.net")
    );
    assert_eq!(status.tailscale_ips, vec!["100.64.0.5", "fd7a::1"]);
}

#[test]
fn parses_needs_login_without_self() {
    let status = parse_tailscale_status(r#"{"BackendState": "NeedsLogin"}"#);
    assert!(status.installed);
    assert_eq!(status.backend_state.as_deref(), Some("NeedsLogin"));
    assert!(status.dns_name.is_none());
    assert!(status.tailscale_ips.is_empty());
}

#[test]
fn serve_status_matches_our_port_only() {
    let json = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"my-pc.tail-1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:18080"}}}}}"#;
    assert_eq!(
        parse_serve_status(json, 18080),
        TailscaleServeStatus {
            active: true,
            url: Some("https://my-pc.tail-1.ts.net/".into())
        }
    );
    assert!(!parse_serve_status(json, 3000).active);
    assert!(!parse_serve_status("{}", 18080).active);
    assert!(!parse_serve_status("not json", 18080).active);
}

#[test]
fn serve_failures_are_classified() {
    let approval = "Serve is not enabled on your tailnet.\nTo enable, visit:\n\n         https://login.tailscale.com/f/serve?node=abc123\n";
    assert_eq!(
        classify_serve_failure(approval),
        TailscaleServeError::NeedsApproval {
            url: Some("https://login.tailscale.com/f/serve?node=abc123".into())
        }
    );
    assert!(matches!(
        classify_serve_failure("Access denied: serve config denied\nUse 'sudo tailscale serve' or 'tailscale set --operator=$USER'"),
        TailscaleServeError::PermissionDenied { .. }
    ));
    assert!(matches!(
        classify_serve_failure("something odd"),
        TailscaleServeError::Failed { .. }
    ));
}

#[test]
fn malformed_json_degrades_to_unknown_state() {
    let status = parse_tailscale_status("not json");
    assert!(status.installed);
    assert!(status.backend_state.is_none());
}
