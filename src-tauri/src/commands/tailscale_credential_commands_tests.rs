use super::*;

#[test]
fn each_key_type_is_tied_to_its_own_tier() {
    assert_eq!(
        mode_for(TailscaleCredentialKind::AuthKey),
        TailscaleCredentialMode::AuthKey
    );
    assert_eq!(
        mode_for(TailscaleCredentialKind::ApiToken),
        TailscaleCredentialMode::Api
    );
}

#[test]
fn outcome_serializes_error_kind_for_the_frontend() {
    let outcome: TailscaleOutcome<TailscaleLoginStatus> =
        Err(TailscaleServeError::ManagementDisabled).into();
    assert_eq!(
        serde_json::to_value(&outcome).expect("json"),
        serde_json::json!({ "value": null, "error": { "kind": "managementDisabled" } })
    );
    let unauthorized: TailscaleOutcome<TailscaleLoginStatus> =
        Err(TailscaleServeError::ApiUnauthorized { status: 401 }).into();
    assert_eq!(
        serde_json::to_value(&unauthorized).expect("json")["error"],
        serde_json::json!({ "kind": "apiUnauthorized", "status": 401 })
    );
}
