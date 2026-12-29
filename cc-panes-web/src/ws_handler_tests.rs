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

#[test]
fn v1_requires_ids_and_deduplicates_across_connections_per_client_and_session() {
    for bad in [
        r#"{"version":2,"requestId":"x"}"#,
        r#"{"version":1}"#,
        r#"{"requestId":"x"}"#,
        r#"{"version":1,"requestId":""}"#,
    ] {
        let mut frame: serde_json::Value = serde_json::from_str(bad).unwrap();
        frame["type"] = "input".into();
        frame["data"] = "x".into();
        assert!(parse_frame(&frame.to_string(), false).is_err());
    }
    let frame = r#"{"version":1,"requestId":"id","type":"input","data":"x"}"#;
    assert!(parse_frame(frame, true).is_err());
    let (_, id) = parse_frame(frame, false).unwrap();
    let id = id.unwrap();
    assert!(remember_command("a", 1, id.clone()).is_ok());
    assert!(remember_command("a", 1, id.clone()).is_err());
    assert!(remember_command("a", 2, id.clone()).is_ok());
    assert!(remember_command("b", 1, id).is_ok());
    assert_eq!(
        parse_frame(
            r#"{"version":1,"requestId":"resize1","type":"resize","cols":80,"rows":24}"#,
            false
        )
        .unwrap()
        .0,
        ClientCommand::Resize(80, 24)
    );
}
