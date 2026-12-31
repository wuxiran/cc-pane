//! 远端工具的 MCP（JSON-RPC）外壳：只有 tools，没有资源与订阅。

use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{json, Value};

use super::shell::Cancel;
use super::tools::{definitions, RemoteTools};

/// 收下一行后要在工作线程里回答的请求。
pub struct Request {
    id: Value,
    message: Value,
    cancel: Cancel,
}

/// 记着正在执行的请求，才能响应取消、退出前等写入收尾。
pub struct Server {
    tools: RemoteTools,
    running: Mutex<HashMap<String, Cancel>>,
    finished: Condvar,
}

impl Server {
    pub fn new(tools: RemoteTools) -> Self {
        Self {
            tools,
            running: Mutex::new(HashMap::new()),
            finished: Condvar::new(),
        }
    }

    fn running(&self) -> MutexGuard<'_, HashMap<String, Cancel>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 在读取线程里按顺序调用：先登记再执行，紧跟着到的取消通知才找得到对应的请求。
    pub fn accept(&self, line: &str) -> Option<Request> {
        if line.trim().is_empty() {
            return None;
        }
        let message = serde_json::from_str(line).unwrap_or(Value::Null);
        if message["method"] == "notifications/cancelled" {
            let id = message["params"]["requestId"].to_string();
            if let Some(cancel) = self.running().get(&id) {
                cancel.cancel();
            }
            return None;
        }
        if !message.is_null() && message["id"].is_null() {
            return None;
        }
        let request = Request {
            id: message["id"].clone(),
            message,
            cancel: Cancel::default(),
        };
        self.running()
            .insert(request.id.to_string(), request.cancel.clone());
        Some(request)
    }

    /// 执行请求并交出回应。`send` 返回之后才算结束，[`Self::shutdown`] 等的就是它。
    /// 已取消的请求按 MCP 约定不再回应。
    pub fn answer(&self, request: Request, send: impl FnOnce(Value)) {
        let response = respond(&self.tools, &request);
        if !request.cancel.is_cancelled() {
            send(response);
        }
        self.running().remove(&request.id.to_string());
        self.finished.notify_all();
    }

    /// Claude 退出：结束前台命令，等在途的写入完成（最多 `limit`）。
    pub fn shutdown(&self, limit: Duration) {
        let running = self.running();
        running.values().for_each(Cancel::cancel);
        let _ = self
            .finished
            .wait_timeout_while(running, limit, |running| !running.is_empty());
    }
}

fn respond(tools: &RemoteTools, request: &Request) -> Value {
    let Request {
        id,
        message,
        cancel,
    } = request;
    let id = id.clone();
    if message.is_null() {
        return error(id, -32700, "Invalid JSON");
    }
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
            let (text, failed) = match tools.call(name, &params["arguments"], cancel) {
                Ok(text) => (text, false),
                Err(error) => (format!("{error:#}"), true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
        }
        method => return error(id, -32601, &format!("Unknown method: {method}")),
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
#[path = "rpc_tests.rs"]
mod tests;
