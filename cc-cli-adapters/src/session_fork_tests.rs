use super::*;
fn options() -> HashMap<String, Value> {
    HashMap::from([("forkSessionId".into(), Value::String("source-id".into()))])
}
#[test]
fn fork_has_independent_identity_and_restart_resumes_child() {
    let mut args = vec![];
    push_claude_session_args(&mut args, &options(), None, Some("child-id")).unwrap();
    assert_eq!(
        args,
        [
            "--resume",
            "source-id",
            "--fork-session",
            "--session-id",
            "child-id"
        ]
    );
    args.clear();
    push_codex_session_args(&mut args, &options(), None).unwrap();
    assert_eq!(args, ["fork", "source-id"]);
    args.clear();
    push_codex_session_args(&mut args, &options(), Some("child-id")).unwrap();
    assert_eq!(args, ["resume", "child-id"]);
    args.clear();
    push_claude_session_args(&mut args, &options(), Some("child-id"), None).unwrap();
    assert_eq!(args, ["--resume", "child-id"]);
}
#[test]
fn only_adapters_with_a_native_fork_launch_report_support() {
    assert!(supports_session_fork("claude"));
    assert!(supports_session_fork("codex"));
    for other in ["grok", "gemini", "opencode", "cursor", "none", ""] {
        assert!(!supports_session_fork(other), "{other}");
    }
}
#[test]
fn fork_ids_must_be_plain_session_ids() {
    assert!(is_valid_fork_session_id(
        "0199a1b2-aaaa-bbbb-cccc-000000000000"
    ));
    for bad in ["", "--last", "-r", "a\nb", "a\u{7}"] {
        assert!(!is_valid_fork_session_id(bad), "{bad:?}");
    }
}
#[test]
fn invalid_fork_never_silently_starts_an_empty_session() {
    for value in [
        Value::Null,
        Value::Bool(true),
        Value::String("--last".into()),
        Value::String("\n".into()),
    ] {
        assert!(push_codex_session_args(
            &mut vec![],
            &HashMap::from([("forkSessionId".into(), value)]),
            None
        )
        .is_err());
    }
}

#[test]
fn resume_by_transcript_swaps_only_the_matching_resume_id() {
    let path = "/acct/projects/-repo/id-1.jsonl";
    let mut args: Vec<String> = ["--add-dir", "id-1", "--resume", "id-1"]
        .map(String::from)
        .into();
    assert!(resume_claude_by_transcript(&mut args, "id-1", path));
    assert_eq!(args, ["--add-dir", "id-1", "--resume", path]);

    let mut other: Vec<String> = ["--resume", "id-2"].map(String::from).into();
    assert!(!resume_claude_by_transcript(&mut other, "id-1", path));
    assert_eq!(other, ["--resume", "id-2"]);

    let mut fork: Vec<String> = ["--resume", "id-1", "--fork-session"]
        .map(String::from)
        .into();
    assert!(!resume_claude_by_transcript(&mut fork, "id-1", path));
    assert_eq!(fork[1], "id-1");
}
