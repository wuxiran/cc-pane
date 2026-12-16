use super::*;

#[test]
fn path_segment_is_percent_encoded() {
    assert_eq!(
        path_with_segment(&["api", "sessions"], "a/b c", &["output"]),
        "/api/sessions/a%2Fb%20c/output"
    );
}
