use super::*;
#[test]
fn readonly_rejects_both_input_and_shared_pty_resize() {
    assert!(parse_command(r#"{"type":"input","data":"x"}"#, true).is_err());
    assert!(parse_command(r#"{"type":"resize","cols":80,"rows":24}"#, true).is_err());
}
#[test]
fn validates_dimensions_without_integer_wraparound_or_arbitrary_small_pane_limits() {
    assert_eq!(
        parse_command(r#"{"type":"resize","cols":18,"rows":4}"#, false).unwrap(),
        ClientCommand::Resize(18, 4)
    );
    for cols in [0, 1, 65536, u64::MAX] {
        assert!(parse_command(
            &serde_json::json!({"type":"resize","cols":cols,"rows":1}).to_string(),
            false
        )
        .is_err());
    }
}
