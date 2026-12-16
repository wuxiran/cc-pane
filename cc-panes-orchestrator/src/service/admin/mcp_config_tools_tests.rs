use super::*;

#[test]
fn test_build_upsert_shared_mcp_server_config_allocates_new_port() {
    let mut config = SharedMcpConfig::default();
    config.servers.insert(
        "context7".into(),
        SharedMcpServerConfig {
            command: "npx".into(),
            args: vec!["-y".into(), "@upstash/context7-mcp".into()],
            env: HashMap::new(),
            shared: true,
            port: 3100,
            bridge_mode: BridgeMode::McpProxy,
            remote: None,
        },
    );

    let (name, server) = build_upsert_shared_mcp_server_config(
        McpUpsertSharedMcpServerParams {
            name: "playwright".into(),
            command: "npx".into(),
            args: Some(vec!["-y".into(), "@playwright/mcp".into()]),
            env: None,
            shared: None,
            port: None,
            bridge_mode: None,
            start: None,
            restart_if_running: None,
        },
        &config,
    )
    .unwrap();

    assert_eq!(name, "playwright");
    assert_eq!(server.port, 3101);
    assert!(server.shared);
    assert_eq!(server.bridge_mode, BridgeMode::McpProxy);
}

#[test]
fn test_build_upsert_shared_mcp_server_config_preserves_existing_optional_fields() {
    let mut config = SharedMcpConfig::default();
    config.servers.insert(
        "context7".into(),
        SharedMcpServerConfig {
            command: "npx".into(),
            args: vec!["-y".into(), "@upstash/context7-mcp".into()],
            env: HashMap::from([("API_KEY".into(), "secret".into())]),
            shared: false,
            port: 3110,
            bridge_mode: BridgeMode::NativeHttp,
            remote: None,
        },
    );

    let (_, server) = build_upsert_shared_mcp_server_config(
        McpUpsertSharedMcpServerParams {
            name: "context7".into(),
            command: "node".into(),
            args: None,
            env: None,
            shared: None,
            port: None,
            bridge_mode: None,
            start: None,
            restart_if_running: None,
        },
        &config,
    )
    .unwrap();

    assert_eq!(server.command, "node");
    assert_eq!(server.args, vec!["-y", "@upstash/context7-mcp"]);
    assert_eq!(
        server.env.get("API_KEY").map(String::as_str),
        Some("secret")
    );
    assert!(!server.shared);
    assert_eq!(server.port, 3110);
    assert_eq!(server.bridge_mode, BridgeMode::NativeHttp);
}

#[test]
fn test_to_masked_mcp_json_masks_nested_env_values() {
    let config = SharedMcpServerConfig {
        command: "npx".into(),
        args: vec!["-y".into(), "server".into()],
        env: HashMap::from([
            ("API_KEY".into(), "secret".into()),
            ("DEBUG".into(), "true".into()),
        ]),
        shared: true,
        port: 3100,
        bridge_mode: BridgeMode::McpProxy,
        remote: None,
    };

    let value = to_masked_mcp_json(&serde_json::json!({
        "server": config,
        "nested": [{ "env": { "TOKEN": "abc" } }]
    }));

    assert_eq!(value["server"]["env"]["API_KEY"], "***");
    assert_eq!(value["server"]["env"]["DEBUG"], "***");
    assert_eq!(value["nested"][0]["env"]["TOKEN"], "***");
    assert_eq!(value["server"]["command"], "npx");
}
