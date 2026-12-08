use cc_cli_adapters::{
    ClaudeAdapter, CliToolAdapter, PermissionRequestCapability, StructuredPermissionRequest,
};
use serde_json::{json, Value};

use crate::common::{
    env::optional_env,
    http::{post_json_response, post_json_response_with_timeout, ApiEndpoint},
    stdin::read_raw_stdin,
};

const PERMISSION_REQUEST_ROUTE: &str = "/api/task-queue/permission-request";
/// 后端把请求交给 leader 审时（202），在这里等 leader 的决定（docs/120）。
const PERMISSION_WAIT_ROUTE: &str = "/api/task-queue/permission-request/wait";
/// 略长于后端 HOLD_SECS(120)，让后端先超时回 204。
const PERMISSION_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(125);

#[derive(Debug, Clone)]
pub(crate) struct PermissionRequestContext {
    pub cli_tool: Option<String>,
    pub pty_session_id: Option<String>,
    pub task_binding_id: Option<String>,
}

pub(crate) struct PermissionResponse {
    pub status: u16,
    pub body: String,
}

pub fn run() {
    let raw = read_raw_stdin().unwrap_or_default();
    let context = PermissionRequestContext {
        cli_tool: optional_env("CC_PANES_CLI_TOOL"),
        pty_session_id: optional_env("CC_PANES_PTY_SESSION_ID"),
        task_binding_id: optional_env("CC_PANES_TASK_BINDING_ID"),
    };

    let to_response =
        |response: Result<crate::common::http::JsonHttpResponse, String>| match response {
            Ok(response) => PermissionResponse {
                status: response.status,
                body: response.body,
            },
            Err(_) => {
                eprintln!(
                    "[cc-panes-cli-hook] permission-request: backend unavailable; no decision"
                );
                PermissionResponse {
                    status: 0,
                    body: String::new(),
                }
            }
        };
    let output =
        process_with_wait(
            &raw,
            context,
            |body| {
                to_response(ApiEndpoint::resolve().and_then(|endpoint| {
                    post_json_response(&endpoint, PERMISSION_REQUEST_ROUTE, body)
                }))
            },
            |body| {
                to_response(ApiEndpoint::resolve().and_then(|endpoint| {
                    post_json_response_with_timeout(
                        &endpoint,
                        PERMISSION_WAIT_ROUTE,
                        body,
                        PERMISSION_WAIT_TIMEOUT,
                    )
                }))
            },
        );

    if let Some(output) = output {
        println!("{output}");
    }
}

/// 只有快请求的旧入口；生产走 `process_with_wait`，这里留给单测。
#[cfg(test)]
pub(crate) fn process<F>(
    raw_stdin: &str,
    context: PermissionRequestContext,
    send: F,
) -> Option<String>
where
    F: FnOnce(&Value) -> PermissionResponse,
{
    process_with_wait(raw_stdin, context, send, |_| PermissionResponse {
        status: 0,
        body: String::new(),
    })
}

/// `send` 是快请求；后端回 202（交给 leader 审）时再用 `wait` 等决定。
pub(crate) fn process_with_wait<F, W>(
    raw_stdin: &str,
    context: PermissionRequestContext,
    send: F,
    wait: W,
) -> Option<String>
where
    F: FnOnce(&Value) -> PermissionResponse,
    W: FnOnce(&Value) -> PermissionResponse,
{
    if context.cli_tool.as_deref() != Some("claude") {
        return None;
    }
    let pty_session_id = context
        .pty_session_id
        .as_deref()
        .filter(|value| !value.is_empty())?;

    let payload: Value = serde_json::from_str(raw_stdin).ok()?;
    let adapter = ClaudeAdapter::new();
    if adapter.permission_request_capability()
        != Some(PermissionRequestCapability::ClaudeSynchronousHook)
    {
        return None;
    }
    let request = adapter.validate_permission_request(&payload).ok()?;
    let body = backend_request_body(pty_session_id, context.task_binding_id, request);
    let first = send(&body);
    if first.status == 202 {
        let request_id = serde_json::from_str::<Value>(&first.body)
            .ok()?
            .get("requestId")?
            .as_str()?
            .to_string();
        return leader_decision_response(wait(&json!({ "requestId": request_id })));
    }
    exact_allow_response(first)
}

/// leader 的决定：allow 放行；deny 带理由拒绝。其余（204 超时等）不输出，Claude 照常弹框。
fn leader_decision_response(response: PermissionResponse) -> Option<String> {
    if response.status != 200 {
        return None;
    }
    let actual: Value = serde_json::from_str(&response.body).ok()?;
    let decision = actual.pointer("/hookSpecificOutput/decision")?;
    let output = match decision.get("behavior")?.as_str()? {
        "allow" => json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "allow" }
            }
        }),
        "deny" => {
            let message: String = decision
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("leader 拒绝")
                .chars()
                .take(2000)
                .collect();
            json!({
                "hookSpecificOutput": {
                    "hookEventName": "PermissionRequest",
                    "decision": { "behavior": "deny", "message": message }
                }
            })
        }
        _ => return None,
    };
    serde_json::to_string(&output).ok()
}

fn backend_request_body(
    pty_session_id: &str,
    task_binding_id: Option<String>,
    request: StructuredPermissionRequest,
) -> Value {
    json!({
        "ptySessionId": pty_session_id,
        "taskBindingId": task_binding_id,
        "cliTool": "claude",
        "payload": {
            "hook_event_name": "PermissionRequest",
            "tool_use_id": request.tool_use_id,
            "tool_name": request.tool_name,
            "tool_input": request.tool_input,
        }
    })
}

fn exact_allow_response(response: PermissionResponse) -> Option<String> {
    if response.status != 200 {
        return None;
    }

    let expected = json!({
        "hookSpecificOutput": {
            "decision": { "behavior": "allow" }
        }
    });
    let actual: Value = serde_json::from_str(&response.body).ok()?;
    if actual != expected {
        return None;
    }
    serde_json::to_string(&expected).ok()
}
