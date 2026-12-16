use super::*;

#[test]
fn stale_queue_ownership_never_returns_an_unattended_allow() {
    use cc_panes_core::services::UnattendedPermissionDecision::*;
    use std::cell::Cell;
    let allowed = Cell::new(false);
    let check = || allowed.get();
    assert_eq!(
        unattended_while_owned(check, || panic!("must not record without authority")).unwrap(),
        NoDecision
    );
    for decision in [AllowNew, AllowExisting] {
        allowed.set(true);
        assert_eq!(
            unattended_while_owned(check, || Ok(decision)).unwrap(),
            decision
        );
        assert_eq!(
            unattended_while_owned(check, || {
                allowed.set(false);
                Ok(decision)
            })
            .unwrap(),
            NoDecision
        );
    }
}

#[tokio::test]
async fn task_queue_permission_request_http_contract_requires_bearer_and_exact_allow() {
    use cc_panes_core::services::UnattendedPermissionDecision;

    let unauthorized = task_queue_permission_http_response(
        &HeaderMap::new(),
        "secret",
        || -> std::result::Result<UnattendedPermissionDecision, String> {
            panic!("unauthorized requests must not reach the responder")
        },
    );
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret".parse().unwrap());
    for decision in [
        UnattendedPermissionDecision::AllowNew,
        UnattendedPermissionDecision::AllowExisting,
    ] {
        let response =
            task_queue_permission_http_response(&headers, "secret", || Ok::<_, String>(decision));
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("allow response body");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({
                "hookSpecificOutput": {
                    "decision": { "behavior": "allow" }
                }
            })
        );
    }
}

#[test]
fn task_queue_permission_request_http_contract_maps_no_decision_and_errors_to_204() {
    use cc_panes_core::services::UnattendedPermissionDecision;

    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret".parse().unwrap());

    let no_decision = task_queue_permission_http_response(&headers, "secret", || {
        Ok::<_, String>(UnattendedPermissionDecision::NoDecision)
    });
    assert_eq!(no_decision.status(), StatusCode::NO_CONTENT);

    let error = task_queue_permission_http_response(&headers, "secret", || {
        Err::<UnattendedPermissionDecision, _>("repository unavailable".to_string())
    });
    assert_eq!(error.status(), StatusCode::NO_CONTENT);
}
