use super::*;
use crate::discovery::IdentityConfidence;

fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read;

    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 2048];
    let header_end = loop {
        let read = stream.read(&mut chunk).expect("read request");
        assert!(read > 0, "connection closed before headers");
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    let content_length = headers
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|value| value.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while bytes.len() < header_end + content_length {
        let read = stream.read(&mut chunk).expect("read body");
        assert!(read > 0, "connection closed before body");
        bytes.extend_from_slice(&chunk[..read]);
    }
    String::from_utf8(bytes).expect("utf8 request")
}

fn write_http_response(
    stream: &mut std::net::TcpStream,
    status: &str,
    body: &str,
    session_id: Option<&str>,
) {
    use std::io::Write;

    let session_header = session_id
        .map(|value| format!("Mcp-Session-Id: {value}\r\n"))
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{session_header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).expect("response");
}

#[test]
fn parses_json_and_sse_responses_by_request_id() {
    let json = r#"{"jsonrpc":"2.0","id":7,"result":{"ok":true}}"#;
    assert_eq!(
        select_jsonrpc_response(json, Some(7)).unwrap()["result"]["ok"],
        true
    );
    let sse =
        "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":8,\"result\":{\"ok\":true}}\r\n\r\n";
    assert_eq!(
        select_jsonrpc_response(sse, Some(8)).unwrap()["result"]["ok"],
        true
    );
}

#[test]
fn rejects_mismatched_response_id() {
    let error =
        select_jsonrpc_response(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#, Some(7)).unwrap_err();
    assert_eq!(error.kind, McpErrorKind::InvalidResponse);
}

#[test]
fn mcp_url_preserves_launch_identity_without_token_query() {
    let endpoint = ServiceEndpoint {
        kind: crate::discovery::ServiceKind::Orchestrator,
        base_url: "http://127.0.0.1:47822".to_string(),
        token: "never-log-me".to_string(),
        pid: 1,
        started_at: 2,
        data_dir: std::path::PathBuf::from("/tmp"),
        identity: IdentityConfidence::Verified,
    };
    let client = McpClient::new(endpoint.clone(), Some("launch id/1".to_string()));
    let url = client.mcp_url().unwrap();
    assert_eq!(url.path(), "/mcp");
    let full = McpClient::new(endpoint, None).with_surface(McpSurface::Full);
    assert_eq!(full.mcp_url().unwrap().path(), "/mcp-full");
    assert_eq!(
        url.query_pairs().collect::<Vec<_>>(),
        vec![("launchId".into(), "launch id/1".into())]
    );
    assert!(!url.as_str().contains("never-log-me"));
}

#[test]
fn client_initializes_and_reuses_downstream_session() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = std::thread::spawn(move || {
        for step in 0..4 {
            let (mut stream, _) = listener.accept().expect("accept");
            let request = read_http_request(&mut stream);
            let lower = request.to_ascii_lowercase();
            assert!(request.starts_with("POST /mcp?launchId=launch%2F42 HTTP/1.1"));
            assert!(lower.contains("authorization: bearer secret"));
            match step {
                0 => {
                    assert!(request.contains(r#""method":"initialize""#));
                    assert!(!lower.contains("mcp-session-id:"));
                    write_http_response(
                        &mut stream,
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"test","version":"1"}}}"#,
                        Some("session-42"),
                    );
                }
                1 => {
                    assert!(request.contains(r#""method":"notifications/initialized""#));
                    assert!(lower.contains("mcp-session-id: session-42"));
                    assert!(lower.contains("mcp-protocol-version: 2025-03-26"));
                    write_http_response(&mut stream, "202 Accepted", "", None);
                }
                2 => {
                    assert!(request.contains(r#""method":"tools/list""#));
                    assert!(lower.contains("mcp-session-id: session-42"));
                    write_http_response(
                        &mut stream,
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"demo","description":"Demo","inputSchema":{"type":"object"}}]}}"#,
                        None,
                    );
                }
                3 => {
                    assert!(request.contains(r#""method":"tools/call""#));
                    assert!(request.contains(r#""name":"demo""#));
                    assert!(lower.contains("mcp-session-id: session-42"));
                    write_http_response(
                        &mut stream,
                        "200 OK",
                        r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"ok"}]}}"#,
                        None,
                    );
                }
                _ => unreachable!(),
            }
        }
    });

    let endpoint = ServiceEndpoint {
        kind: crate::discovery::ServiceKind::Orchestrator,
        base_url: format!("http://{addr}"),
        token: "secret".to_string(),
        pid: 1,
        started_at: 2,
        data_dir: std::path::PathBuf::from("/tmp"),
        identity: IdentityConfidence::Verified,
    };
    let mut client = McpClient::new(endpoint, Some("launch/42".to_string()))
        .with_timeout(Duration::from_secs(2));
    let tools = client.list_tools().expect("list tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(client.session_id(), Some("session-42"));
    let result = client.call_tool("demo", json!({})).expect("call tool");
    assert_eq!(result["content"][0]["text"], "ok");
    server.join().expect("server");
}
