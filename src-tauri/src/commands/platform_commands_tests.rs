use super::detect_display_server;

#[test]
fn explicit_session_type_has_priority() {
    assert_eq!(
        detect_display_server(Some("wayland"), None, Some(":0")),
        Some("wayland")
    );
    assert_eq!(
        detect_display_server(Some(" X11 "), Some("wayland-0"), None),
        Some("x11")
    );
}

#[test]
fn falls_back_to_display_environment() {
    assert_eq!(
        detect_display_server(None, Some("wayland-0"), Some(":0")),
        Some("wayland")
    );
    assert_eq!(
        detect_display_server(None, Some(""), Some(":0")),
        Some("x11")
    );
    assert_eq!(detect_display_server(None, Some(" "), Some("")), None);
}
