use super::*;

#[test]
fn http_failures_keep_the_panel_error_kinds() {
    assert_eq!(http_error(DeviceHttpError::Unauthorized).0, "unauthorized");
    assert_eq!(
        http_error(DeviceHttpError::Unreachable("refused".into())),
        ("unreachable", "refused".to_string())
    );
    assert_eq!(
        http_error(DeviceHttpError::Status(500, None, "boom".into())),
        ("error", "HTTP 500: boom".to_string())
    );
}
