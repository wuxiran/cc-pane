//! Authentication retries the operation the user actually requested. In
//! particular, authenticating a load must not replace it with session/new.
use super::*;

pub(super) async fn retry<T, F, Fut>(
    session: &AcpChatSession,
    initialize: &Value,
    mut request: F,
) -> AppResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = AppResult<T>>,
{
    if !session.allow_auth {
        return request().await;
    }
    retry_operation(request, |error| authenticate(session, initialize, error)).await
}

async fn retry_operation<T, F, Fut, A, Auth>(mut request: F, authenticate: A) -> AppResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = AppResult<T>>,
    A: FnOnce(AppError) -> Auth,
    Auth: std::future::Future<Output = AppResult<()>>,
{
    match request().await {
        Err(error) if is_auth_required(&error) => {
            authenticate(error).await?;
            request().await
        }
        result => result,
    }
}

async fn authenticate(
    session: &AcpChatSession,
    initialize: &Value,
    original: AppError,
) -> AppResult<()> {
    let methods = initialize
        .get("authMethods")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for method in &methods {
        // ACP terminal authentication is a separate interactive process. The
        // client does not advertise `clientCapabilities.auth.terminal`, and
        // MUST NOT send its descriptor through the protocol `authenticate`
        // request (ACP v1 authentication §terminal).
        if method.get("type").and_then(Value::as_str) == Some("terminal") {
            continue;
        }
        let Some(id) = method.get("id").and_then(Value::as_str) else {
            continue;
        };
        match tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            session.request("authenticate", json!({"methodId": id})),
        )
        .await
        {
            Ok(Ok(_)) => {
                session.emit(
                    "notification",
                    json!({"method":"ccpanes/authenticated", "params":{"methodId":id}}),
                );
                return Ok(());
            }
            Ok(Err(error)) => {
                debug!(chat_id = %session.chat_id, method_id = id, %error, "ACP authenticate rejected")
            }
            Err(_) => {
                debug!(chat_id = %session.chat_id, method_id = id, "ACP authenticate timed out")
            }
        }
    }
    let names = methods
        .iter()
        .filter_map(|method| {
            method
                .get("name")
                .or_else(|| method.get("id"))
                .and_then(Value::as_str)
        })
        .collect::<Vec<_>>();
    Err(AppError::coded(
        "ACP_AUTH_REQUIRED",
        if names.is_empty() {
            original.to_string()
        } else {
            format!(
                "{original}\n该引擎需要先登录，可用方式：{}。请在终端里完成登录后重试。",
                names.join(" / ")
            )
        },
    ))
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
