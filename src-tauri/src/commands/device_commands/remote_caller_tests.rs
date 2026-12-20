use super::*;

/// 与 A 的校验同一条规则：`^[a-z0-9][a-z0-9_-]{0,39}$` 且不是 `ccpanes`。
fn passes_extra_mcp_validation(name: &str) -> bool {
    let bytes = name.as_bytes();
    name != "ccpanes"
        && (1..=40).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

#[test]
fn slug_normalizes_and_bounds_names() {
    assert_eq!(mcp_slug("wuxirandeMacBook-Pro-6"), "wuxirandemacbook-pro-6");
    assert_eq!(mcp_slug("吴翕然的MacBook Pro (5)"), "macbook-pro-5");
    assert_eq!(mcp_slug("--A__b..c--"), "a-b-c");
    assert_eq!(mcp_slug("中文"), "host");
    assert_eq!(mcp_slug(""), "host");
    assert_eq!(mcp_slug("HUB"), "hub-host");
    let long = mcp_slug(&"ab-".repeat(30));
    assert!(long.len() <= 31, "{long}");
    assert!(!long.ends_with('-'), "{long}");
}

#[test]
fn server_name_prefers_first_hostname_label_and_passes_validation() {
    assert_eq!(
        mcp_server_name(
            Some("wuxirandeMacBook-Pro-6.local"),
            Some("吴翕然的MacBook Pro")
        ),
        "ccpanes-wuxirandemacbook-pro-6"
    );
    assert_eq!(
        mcp_server_name(None, Some("吴翕然的MacBook Pro")),
        "ccpanes-macbook-pro"
    );
    assert_eq!(mcp_server_name(Some(".local"), None), "ccpanes-host");
    for raw in ["x", "中文", &"z".repeat(200), "Mac.local", "hub"] {
        let name = mcp_server_name(Some(raw), None);
        assert!(passes_extra_mcp_validation(&name), "{name}");
        assert_ne!(name, "ccpanes-hub");
    }
}

#[test]
fn injects_only_for_direct_devices_when_enabled() {
    let direct = DeviceConnection::Direct {
        base_url: "http://100.64.0.2:18765".into(),
    };
    let ssh = DeviceConnection::Ssh {
        machine_id: "m".into(),
        remote_port: 18765,
    };
    assert!(should_inject(true, Some(&direct)).is_ok());
    assert!(should_inject(false, Some(&direct)).is_err());
    assert!(should_inject(true, Some(&ssh)).is_err());
    assert!(should_inject(true, None).is_err());
}

#[test]
fn parses_device_host_and_port() {
    assert_eq!(
        device_host_port("http://100.64.0.2:18765/"),
        Some(("100.64.0.2".to_string(), 18765))
    );
    assert_eq!(
        device_host_port("http://box.tail1234.ts.net"),
        Some(("box.tail1234.ts.net".to_string(), 80))
    );
    assert_eq!(
        device_host_port("http://[fd7a::1]:18765"),
        Some(("fd7a::1".to_string(), 18765))
    );
    assert_eq!(device_host_port("not a url"), None);
}

#[test]
fn loopback_device_uses_ipv4_loopback() {
    let loopback: SocketAddr = "127.0.0.1:18765".parse().unwrap();
    assert_eq!(
        local_ip_toward(loopback),
        Some(IpAddr::V4(Ipv4Addr::LOCALHOST))
    );
    let v6_loopback: SocketAddr = "[::1]:18765".parse().unwrap();
    assert_eq!(
        local_ip_toward(v6_loopback),
        Some(IpAddr::V4(Ipv4Addr::LOCALHOST))
    );
}

#[test]
fn reachability_requires_ipv4_and_a_non_loopback_bind_for_remote_peers() {
    let lan: IpAddr = "192.168.1.5".parse().unwrap();
    let lo: IpAddr = "127.0.0.1".parse().unwrap();
    let v6: IpAddr = "fd7a::5".parse().unwrap();
    assert!(check_reachable(Some("0.0.0.0"), lan).is_ok());
    assert!(check_reachable(None, lan).is_ok());
    assert!(check_reachable(Some("127.0.0.1"), lan).is_err());
    assert!(check_reachable(Some("127.0.0.1"), lo).is_ok());
    assert!(check_reachable(Some("0.0.0.0"), v6).is_err());
}

#[test]
fn builds_http_mcp_with_query_token_and_bracketed_ipv6() {
    let server = build_server(
        "ccpanes-mac".into(),
        "192.168.1.5".parse().unwrap(),
        47821,
        "ccp_guest_abc",
    );
    assert_eq!(
        server.url,
        "http://192.168.1.5:47821/mcp?token=ccp_guest_abc"
    );
    assert!(server.headers.is_empty());
    let v6 = build_server("n".into(), "fd7a::5".parse().unwrap(), 47821, "t");
    assert_eq!(v6.url, "http://[fd7a::5]:47821/mcp?token=t");
}
