use super::*;
use std::cell::Cell;

#[tokio::test]
async fn authentication_retries_the_same_operation_once() {
    let calls = Cell::new(0);
    let auth_calls = Cell::new(0);
    let value = retry_operation(
        || {
            let attempt = calls.get();
            calls.set(attempt + 1);
            async move {
                if attempt == 0 {
                    Err(AppError::coded("ACP_AUTH_REQUIRED", "login"))
                } else {
                    Ok("original-session")
                }
            }
        },
        |_| async {
            auth_calls.set(auth_calls.get() + 1);
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(value, "original-session");
    assert_eq!(calls.get(), 2);
    assert_eq!(auth_calls.get(), 1);
}

#[tokio::test]
async fn failed_login_does_not_retry_or_create_a_different_operation() {
    let calls = Cell::new(0);
    let error = retry_operation::<(), _, _, _, _>(
        || {
            calls.set(calls.get() + 1);
            async { Err(AppError::coded("ACP_AUTH_REQUIRED", "login")) }
        },
        |_| async { Err(AppError::coded("ACP_AUTH_REQUIRED", "denied")) },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), Some("ACP_AUTH_REQUIRED"));
    assert_eq!(calls.get(), 1);
}

#[tokio::test]
async fn ordinary_request_errors_do_not_start_authentication() {
    let result = retry_operation::<(), _, _, _, _>(
        || async { Err(AppError::coded("ACP_AGENT_ERROR", "session not found")) },
        |_| async { panic!("must not authenticate unrelated failures") },
    )
    .await;
    assert_eq!(result.unwrap_err().code(), Some("ACP_AGENT_ERROR"));
}
