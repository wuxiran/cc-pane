use super::*;

#[test]
fn terminal_path_link_route_maps_typed_errors_without_paths() {
    let (status, body) = terminal_path_link_error(AppError::coded(
        "TERMINAL_PATH_OUTSIDE_ROOT",
        "The terminal path is outside the session project",
    ));
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body.0.code(), Some("TERMINAL_PATH_OUTSIDE_ROOT"));
    assert!(!body.0.message().contains("C:\\"));
}

#[test]
fn terminal_path_link_route_fails_closed_without_context() {
    let error =
        resolve_terminal_path_link_for_context(None, "src/main.rs").expect_err("missing context");
    assert_eq!(error.code(), Some("TERMINAL_PATH_CONTEXT_UNAVAILABLE"));
}
