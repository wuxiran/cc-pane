//! 远端工具的 MCP（JSON-RPC）外壳：只有 tools，没有资源与订阅。

use serde_json::{json, Value};

use super::tools::{definitions, RemoteTools};

/// 处理一行消息；通知返回 `None`。
pub fn handle(tools: &RemoteTools, line: &str) -> Option<Value> {
    if line.trim().is_empty() {
        return None;
    }
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Some(error(Value::Null, -32700, "Invalid JSON"));
    };
    let id = message.get("id").filter(|id| !id.is_null())?.clone();
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "ccpanes-remote", "version": env!("CARGO_PKG_VERSION") },
            "instructions": format!(
                "Files and commands of the project at {} on the remote machine. Use these tools for all project work.",
                tools.root().as_str()
            ),
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": definitions(tools.root()) }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let (text, failed) = match tools.call(name, &params["arguments"]) {
                Ok(text) => (text, false),
                Err(error) => (format!("{error:#}"), true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
        }
        method => return Some(error(id, -32601, &format!("Unknown method: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
#[path = "rpc_tests.rs"]
mod tests;
