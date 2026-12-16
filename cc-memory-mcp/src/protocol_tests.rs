use super::*;

#[test]
fn test_deserialize_json_rpc_request() {
    let json = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let req: JsonRpcRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.jsonrpc, "2.0");
    assert_eq!(req.method, "initialize");
    assert!(req.id.is_some());

    // 不带 params 时为 null
    let json = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
    let req: JsonRpcRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.method, "tools/list");
    assert!(req.params.is_null());
}

#[test]
fn test_serialize_initialize_result() {
    let result = InitializeResult {
        protocol_version: "2024-11-05".to_string(),
        capabilities: ServerCapabilities {
            tools: ToolsCapability {
                list_changed: false,
            },
        },
        server_info: ServerInfo {
            name: "cc-memory-mcp".to_string(),
            version: "0.1.0".to_string(),
        },
    };
    let json = serde_json::to_string(&result).unwrap();
    assert!(json.contains("protocolVersion"));
    assert!(json.contains("2024-11-05"));
    assert!(json.contains("listChanged"));
}
