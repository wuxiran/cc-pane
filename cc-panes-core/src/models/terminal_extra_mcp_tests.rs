use super::{redact_url_query, CreateSessionRequest, ExtraMcpServer};
use std::collections::BTreeMap;

fn base_json() -> serde_json::Value {
    serde_json::json!({
        "projectPath": "/tmp/project",
        "cols": 80,
        "rows": 24,
    })
}

#[test]
fn old_json_without_extra_mcp_servers_deserializes_to_empty() {
    let request: CreateSessionRequest = serde_json::from_value(base_json()).unwrap();
    assert!(request.extra_mcp_servers.is_empty());
}

#[test]
fn empty_extra_mcp_servers_is_omitted_when_serialized() {
    let request: CreateSessionRequest = serde_json::from_value(base_json()).unwrap();
    let value = serde_json::to_value(&request).unwrap();
    assert!(value.get("extraMcpServers").is_none());
}

#[test]
fn extra_mcp_servers_round_trip_in_camel_case() {
    let mut json = base_json();
    json["extraMcpServers"] = serde_json::json!([
        {
            "name": "ccpanes-mac",
            "url": "http://192.168.1.2:4000/mcp",
            "headers": { "Authorization": "Bearer secret" }
        },
        { "name": "plain", "url": "https://example.com/mcp" }
    ]);
    let request: CreateSessionRequest = serde_json::from_value(json).unwrap();
    assert_eq!(request.extra_mcp_servers.len(), 2);
    assert_eq!(
        request.extra_mcp_servers[0].headers.get("Authorization"),
        Some(&"Bearer secret".to_string())
    );
    assert!(request.extra_mcp_servers[1].headers.is_empty());

    let value = serde_json::to_value(&request).unwrap();
    let servers = value["extraMcpServers"].as_array().unwrap();
    assert_eq!(servers[0]["name"], "ccpanes-mac");
    assert_eq!(servers[0]["headers"]["Authorization"], "Bearer secret");
    // 空 headers 不序列化
    assert!(servers[1].get("headers").is_none());
}

#[test]
fn debug_hides_header_values_and_url_query() {
    let server = ExtraMcpServer {
        name: "ccpanes-mac".to_string(),
        url: "http://10.0.0.2:4000/mcp?token=topsecret".to_string(),
        headers: BTreeMap::from([("Authorization".to_string(), "Bearer hunter2".to_string())]),
    };
    let printed = format!("{server:?}");
    assert!(printed.contains("ccpanes-mac"));
    assert!(printed.contains("Authorization"));
    assert!(!printed.contains("hunter2"));
    assert!(!printed.contains("topsecret"));

    let mut request: CreateSessionRequest = serde_json::from_value(base_json()).unwrap();
    request.extra_mcp_servers.push(server);
    let printed = format!("{request:?}");
    assert!(!printed.contains("hunter2"));
    assert!(!printed.contains("topsecret"));
}

#[test]
fn redact_url_query_strips_query_and_fragment() {
    assert_eq!(
        redact_url_query("http://h/mcp?token=x"),
        "http://h/mcp?<redacted>"
    );
    assert_eq!(
        redact_url_query("http://h/mcp#frag"),
        "http://h/mcp?<redacted>"
    );
    assert_eq!(redact_url_query("http://h/mcp"), "http://h/mcp");
}
