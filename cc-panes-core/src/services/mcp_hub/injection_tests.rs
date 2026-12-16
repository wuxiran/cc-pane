use super::*;
use crate::models::shared_mcp::{BridgeMode, SharedMcpRemote};

fn local(port: u16) -> SharedMcpServerConfig {
    SharedMcpServerConfig {
        command: "npx".into(),
        args: vec![],
        env: HashMap::new(),
        shared: true,
        port,
        bridge_mode: BridgeMode::McpProxy,
        remote: None,
    }
}

fn remote(transport: &str) -> SharedMcpServerConfig {
    SharedMcpServerConfig {
        remote: Some(SharedMcpRemote {
            url: "https://example.com/mcp".into(),
            transport: transport.into(),
            headers: HashMap::new(),
        }),
        ..local(0)
    }
}

fn config() -> SharedMcpConfig {
    let mut config = SharedMcpConfig::default();
    config.servers.insert("fetch".into(), local(3100));
    config.servers.insert("chrome devtools".into(), local(3101));
    config.servers.insert("cloud".into(), remote("http"));
    config.servers.insert("legacy".into(), remote("sse"));
    config
}

fn urls() -> HashMap<String, String> {
    HashMap::from([
        ("fetch".to_string(), "http://127.0.0.1:3100/mcp".to_string()),
        (
            "chrome devtools".to_string(),
            "http://127.0.0.1:3101/mcp".to_string(),
        ),
        ("cloud".to_string(), "https://example.com/mcp".to_string()),
        ("legacy".to_string(), "https://example.com/sse".to_string()),
    ])
}

#[test]
fn rewrites_routable_servers_into_one_hub_entry_and_keeps_sse() {
    let result = apply_hub_injection(&urls(), &config(), 4567, "tok").unwrap();
    assert_eq!(result.covered, vec!["chrome devtools", "cloud", "fetch"]);
    let mut keys: Vec<_> = result.urls.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, vec!["ccpanes-hub", "legacy"]);
    let url = &result.urls["ccpanes-hub"];
    assert!(url.starts_with("http://127.0.0.1:4567/mcp-hub?token=tok&servers="));
    let query = url.split_once('?').map(|(_, q)| q);
    assert_eq!(servers_from_query(query).unwrap(), result.covered);
}

#[test]
fn nothing_routable_means_no_rewrite() {
    let only_sse = HashMap::from([("legacy".to_string(), "https://example.com/sse".to_string())]);
    assert!(apply_hub_injection(&only_sse, &config(), 1, "t").is_none());
    assert!(apply_hub_injection(&HashMap::new(), &config(), 1, "t").is_none());
}

#[test]
fn user_server_named_like_the_hub_blocks_rewrite() {
    let mut config = config();
    config.servers.insert(HUB_SERVER_NAME.into(), local(3199));
    assert!(apply_hub_injection(&urls(), &config, 1, "t").is_none());
}

#[test]
fn missing_servers_query_is_unrestricted() {
    assert_eq!(servers_from_query(Some("token=x")), None);
    assert_eq!(servers_from_query(None), None);
    assert_eq!(servers_from_query(Some("servers=")), Some(vec![]));
}
