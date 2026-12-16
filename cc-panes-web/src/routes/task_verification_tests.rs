use super::*;

#[test]
fn maps_only_known_request_errors_to_client_statuses() {
    for (code, expected) in [
        ("VERIFICATION_INVALID_REQUEST", StatusCode::BAD_REQUEST),
        ("NOT_FOUND", StatusCode::NOT_FOUND),
        ("VERIFICATION_RUNNING", StatusCode::CONFLICT),
        ("COMPLETION_CONFLICT", StatusCode::CONFLICT),
        ("COMPLETION_NOT_READY", StatusCode::CONFLICT),
    ] {
        assert_eq!(service_error(AppError::coded(code, "expected")).0, expected);
    }
}

#[test]
fn preserves_io_failures_as_server_errors() {
    let error = AppError::from(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "evidence directory unavailable",
    ));
    let (status, message) = service_error(error);
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(message.contains("evidence directory unavailable"));
}

#[test]
fn unknown_codes_and_uncoded_failures_are_server_errors() {
    assert_eq!(
        service_error(AppError::coded("OTHER_FAILURE", "failure")).0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        service_error(AppError::from("snapshot failed")).0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
}
