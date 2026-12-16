use super::*;

pub(super) async fn fork_session(
    session: &AcpChatSession,
    source: &str,
    capabilities: Option<&Value>,
    cwd: &str,
    mcp_servers: &[Value],
) -> AppResult<(String, Value)> {
    request_fork(source, capabilities, cwd, mcp_servers, |params| {
        session.request("session/fork", params)
    })
    .await
}

async fn request_fork<F, Fut>(
    source: &str,
    capabilities: Option<&Value>,
    cwd: &str,
    mcp_servers: &[Value],
    request: F,
) -> AppResult<(String, Value)>
where
    F: FnOnce(Value) -> Fut,
    Fut: std::future::Future<Output = AppResult<Value>>,
{
    if !supports_fork(capabilities) {
        return Err(AppError::coded(
            "ACP_FORK_UNSUPPORTED",
            "This agent does not support independent conversation forks",
        ));
    }
    let response = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        request(json!({
            "sessionId": source, "cwd": cwd, "mcpServers": mcp_servers,
        })),
    )
    .await
    .map_err(|_| AppError::coded("ACP_HANDSHAKE_TIMEOUT", "ACP session/fork timed out"))??;
    let child = fork_id(source, &response)?;
    Ok((child, response))
}

fn supports_fork(capabilities: Option<&Value>) -> bool {
    capabilities
        .and_then(|v| v.pointer("/sessionCapabilities/fork"))
        .is_some_and(Value::is_object)
}

fn fork_id(source: &str, response: &Value) -> AppResult<String> {
    response
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.eq_ignore_ascii_case(source.trim()))
        .map(str::to_owned)
        .ok_or_else(|| {
            AppError::coded(
                "ACP_FORK_INVALID",
                "Fork did not return an independent session ID",
            )
        })
}

#[cfg(test)]
#[path = "fork_tests.rs"]
mod tests;
