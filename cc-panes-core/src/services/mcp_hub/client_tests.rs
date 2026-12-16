use super::*;

#[test]
fn selects_plain_json_response() {
    let body = r#"{"jsonrpc":"2.0","id":3,"result":{"ok":true}}"#;
    assert_eq!(select_response(body, 3).unwrap()["result"]["ok"], true);
    assert!(select_response(body, 4).is_err());
}

#[test]
fn selects_sse_response_skipping_notifications() {
    let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n\
                    event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"tools\":[]}}\n\n";
    let value = select_response(body, 7).unwrap();
    assert!(value["result"]["tools"].is_array());
}

#[test]
fn loopback_detection() {
    assert!(is_loopback_url("http://127.0.0.1:3100/mcp"));
    assert!(is_loopback_url("http://localhost:3100/mcp"));
    assert!(!is_loopback_url("https://mcp.example.com/mcp"));
}

#[test]
fn selects_from_batch() {
    let body = r#"[{"jsonrpc":"2.0","id":1,"result":1},{"jsonrpc":"2.0","id":2,"result":2}]"#;
    assert_eq!(select_response(body, 2).unwrap()["result"], 2);
}
