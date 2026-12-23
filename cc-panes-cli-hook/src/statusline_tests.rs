use super::*;

#[test]
fn rate_limits_from_the_statusline_payload_are_kept_verbatim() {
    let raw = br#"{"session_id":"s","rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1738425600},"seven_day":{"used_percentage":41.2,"resets_at":1738857600}}}"#;

    let record = build_record(raw, "/acct".to_string(), 42).unwrap();

    assert_eq!(record.account, "/acct");
    assert_eq!(record.observed_at, 42);
    assert_eq!(record.rate_limits["seven_day"]["used_percentage"], 41.2);
}

#[test]
fn payloads_without_usable_rate_limits_are_ignored() {
    for raw in [
        &b"not json"[..],
        br#"{"session_id":"s"}"#,
        br#"{"rate_limits":{}}"#,
        br#"{"rate_limits":{"five_hour":{"resets_at":1}}}"#,
    ] {
        assert!(build_record(raw, String::new(), 0).is_none());
    }
}

#[cfg(not(windows))]
#[test]
fn chained_command_receives_the_same_stdin_and_its_exit_code_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("seen");
    let command = format!("cat > '{}'; exit 3", out.display());

    let code = run_chained(&command, b"{\"x\":1}");

    assert_eq!(code, 3);
    assert_eq!(std::fs::read(out).unwrap(), b"{\"x\":1}");
}
