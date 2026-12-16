use super::*;

#[test]
fn parses_tailnet_peers() {
    let json = r#"{
            "BackendState": "Running",
            "Peer": {
                "nodekey:a": {"HostName": "studio", "DNSName": "studio.tail1.ts.net.", "TailscaleIPs": ["100.64.0.2", "fd7a::2"], "Online": true},
                "nodekey:b": {"HostName": "phone", "TailscaleIPs": [], "Online": true},
                "nodekey:c": {"HostName": "laptop", "TailscaleIPs": ["100.64.0.3"], "Online": false}
            }
        }"#;
    let peers = parse_tailnet_peers(json).unwrap();
    assert_eq!(peers.len(), 2);
    assert_eq!(peers[0].host_name, "laptop");
    assert!(!peers[0].online);
    assert_eq!(peers[1].dns_name.as_deref(), Some("studio.tail1.ts.net"));
    assert_eq!(peers[1].ips, vec!["100.64.0.2".parse::<IpAddr>().unwrap()]);
    assert!(parse_tailnet_peers("{}").unwrap().is_empty());
    assert!(parse_tailnet_peers("nope").is_err());
}
