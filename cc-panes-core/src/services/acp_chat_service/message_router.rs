//! Routing one decoded JSON-RPC message from the agent.
use super::*;
use permission_requests::handle_permission_request;

pub(super) async fn route_message(session: &Arc<AcpChatSession>, message: Value) {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id");
    match (method, id) {
        // Incoming request from the agent.
        (Some(method), Some(id)) => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            handle_request(session, method, id.clone(), params).await;
        }
        // Notification from the agent.
        (Some(method), None) => {
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            handle_notification(session, method, params).await;
        }
        // Response to one of our requests.
        (None, Some(id)) => {
            complete_request(session, id, &message).await;
        }
        (None, None) => {
            session.emit(
                "protocol_noise",
                json!({"error": "ACP message had neither method nor id"}),
            );
        }
    }
}

async fn handle_request(session: &Arc<AcpChatSession>, method: &str, id: Value, params: Value) {
    if method == "session/request_permission" {
        handle_permission_request(session, id, params).await;
    } else if method == "elicitation/create" {
        elicitation::register(session, id, params).await;
    } else if method.starts_with("fs/") || method.starts_with("terminal/") {
        serve_client_request(session, method, id, params).await;
    } else {
        let error = json!({
            "code": JSONRPC_METHOD_NOT_FOUND,
            "message": format!("CC-Panes does not support '{method}'"),
        });
        if let Err(write_error) = session.respond(&id, Err(error)).await {
            debug!(chat_id = %session.chat_id, error = %write_error, "failed to reject ACP request");
        }
    }
}

/// 客户端能力（acp_client_ops）。`terminal/wait_for_exit` 会阻塞到进程退出，
/// 必须离开读循环跑，否则 agent 后续的 session/update 全被卡住。
async fn serve_client_request(
    session: &Arc<AcpChatSession>,
    method: &str,
    id: Value,
    params: Value,
) {
    let session = session.clone();
    let method = method.to_string();
    let mutation = if matches!(method.as_str(), "fs/write_text_file" | "terminal/create") {
        Some(session.client_writes.clone().read_owned().await)
    } else {
        None
    };
    tokio::spawn(async move {
        let _mutation = mutation;
        let result = if _mutation.is_some()
            && session.snapshot.read().await.phase != AcpChatPhase::Generating
        {
            Err(
                json!({"code":-32600,"message":"Mutating client tools require an active recorded turn"}),
            )
        } else {
            handle_client_request(&session, &method, &params).await
        };
        if let Err(write_error) = session.respond(&id, result).await {
            debug!(chat_id = %session.chat_id, method = %method, error = %write_error, "failed to answer ACP client request");
        }
    });
}

async fn handle_notification(session: &Arc<AcpChatSession>, method: &str, params: Value) {
    if method == "$/cancel_request" {
        if let Some(id) = params.get("requestId") {
            if let Some(key) = session.pending_elicitations.cancel_request(id).await {
                session.emit("elicitation_cancelled", json!({"requestKey":key}));
            }
        }
    } else if method == "session/update" {
        // agent 可以自主换模式（例如 plan 模式跑完自动切回）；快照要跟上，
        // 否则头部的模式选择器显示陈旧值。
        if let Some(grant) = &session.prepared {
            grant.observe_update(&params["update"]);
        }
        sync_mode_update_into_snapshot(session, &params).await;
        sync_config_options_into_snapshot(session, &params).await;
        remember_tool_kind(session, &params);
        session.rate_limits().observe(&params);
        session
            .edits
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remember(&params);
        sync_agent_title_into_meta(session, &params).await;
        goal::sync_into_snapshot(session, &params).await;
        session.emit("update", params);
    } else {
        // Unknown notifications stay visible for protocol drift.
        session.emit("notification", json!({"method": method, "params": params}));
    }
}

async fn complete_request(session: &AcpChatSession, id: &Value, message: &Value) {
    let Some(id) = id.as_u64() else {
        return;
    };
    let sender = session.pending.lock().await.remove(&id);
    if let Some(sender) = sender {
        let result = match message.get("error") {
            Some(error) if !error.is_null() => Err(error.clone()),
            _ => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = sender.send(result);
    }
}

/// Dispatch one agent→client capability request. Every branch answers JSON-RPC
/// errors in-band; only I/O to the agent itself surfaces as `Err` at the call site.
async fn handle_client_request(
    session: &Arc<AcpChatSession>,
    method: &str,
    params: &Value,
) -> crate::services::acp_client_ops::RpcResult {
    use crate::services::acp_client_ops as ops;
    if session.remote {
        return Err(json!({
            "code": JSONRPC_METHOD_NOT_FOUND,
            "message": format!("'{method}' is unavailable in a remote session"),
        }));
    }
    match method {
        "fs/read_text_file" => ops::fs_read_text_file(params).await,
        "fs/write_text_file" => ops::fs_write_text_file(params).await,
        "terminal/create" => {
            let emitter_session = session.clone();
            let origin_run = session.recorded_run_id();
            let emitter: ops::TerminalEmitter = Arc::new(move |payload| {
                if let Some(id) = &origin_run {
                    emitter_session
                        .journal
                        .event(id, "terminal_output", &payload);
                }
                emitter_session.emit_live("terminal_output", payload);
            });
            session
                .terminals
                .create(params, &session.cwd, emitter)
                .await
        }
        "terminal/output" => session.terminals.output(params).await,
        "terminal/wait_for_exit" => session.terminals.wait_for_exit(params).await,
        "terminal/kill" => session.terminals.kill(params).await,
        "terminal/release" => session.terminals.release(params).await,
        other => Err(json!({
            "code": JSONRPC_METHOD_NOT_FOUND,
            "message": format!("CC-Panes does not support '{other}'"),
        })),
    }
}

/// 记 toolCallId → kind（tool_call / tool_call_update 带 kind 时）。有界：超过
/// 上限整体清空——一轮对话的工具调用远到不了这个数，清空只影响极端长会话里
/// 早已结束的调用。
const TOOL_KIND_CACHE_LIMIT: usize = 512;

fn remember_tool_kind(session: &Arc<AcpChatSession>, params: &Value) {
    let Some(update) = params.get("update") else {
        return;
    };
    let variant = update.get("sessionUpdate").and_then(Value::as_str);
    if !matches!(variant, Some("tool_call") | Some("tool_call_update")) {
        return;
    }
    let (Some(call_id), Some(kind)) = (
        update.get("toolCallId").and_then(Value::as_str),
        update.get("kind").and_then(Value::as_str),
    ) else {
        return;
    };
    if kind.is_empty() {
        return;
    }
    let mut cache = session
        .tool_kinds
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= TOOL_KIND_CACHE_LIMIT && !cache.contains_key(call_id) {
        cache.clear();
    }
    cache.insert(call_id.to_string(), kind.to_string());
}
