use super::*;

#[test]
fn service_error_codes_map_to_client_statuses() {
    assert_eq!(
        status_for_code("AUTOMATION_NOT_FOUND"),
        StatusCode::NOT_FOUND
    );
    for code in [
        "AUTOMATION_BAD_ID",
        "AUTOMATION_NAME_REQUIRED",
        "AUTOMATION_PROMPT_REQUIRED",
        "AUTOMATION_CWD_INVALID",
        "AUTOMATION_BAD_SCHEDULE",
        "ACP_ENGINE_UNKNOWN",
    ] {
        assert_eq!(status_for_code(code), StatusCode::BAD_REQUEST, "{code}");
    }
    assert_eq!(
        status_for_code("SOMETHING_ELSE"),
        StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[test]
fn malformed_body_is_a_coded_400() {
    let error = serde_json::from_slice::<EnabledBody>(b"{\"enabled\":\"yes\"}")
        .expect_err("string is not a bool");
    assert_eq!(bad_body(error).status(), StatusCode::BAD_REQUEST);
}
