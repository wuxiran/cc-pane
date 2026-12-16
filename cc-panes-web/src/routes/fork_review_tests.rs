use super::*;

#[test]
fn preserves_server_failures_and_explicit_client_error_categories() {
    assert_eq!(
        error(AppError::from("Disk full; recovery snapshot: adopt-id")).0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        error(AppError::coded("FORK_INVALID_REQUEST", "Invalid ID")).0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        error(AppError::NotFound("Missing record".into())).0,
        StatusCode::NOT_FOUND
    );
    for code in ["FORK_CHANGED", "FORK_CONFLICT", "FORK_APPLY_BUSY"] {
        assert_eq!(
            error(AppError::coded(code, "Conflict")).0,
            StatusCode::CONFLICT
        );
    }
}
