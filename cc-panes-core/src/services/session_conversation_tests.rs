use super::*;
use std::io::Write;

fn record(cli: &str, resume: Option<&str>) -> LaunchRecord {
    LaunchRecord {
        id: 1,
        project_id: "launch-1".into(),
        project_name: "proj".into(),
        project_path: "/repo".into(),
        launched_at: "2026-01-01".into(),
        pty_session_id: Some("pty-1".into()),
        resume_session_id: resume.map(str::to_string),
        cli_tool: cli.into(),
        runtime_kind: "local".into(),
        wsl_distro: None,
        last_prompt: None,
        workspace_name: None,
        workspace_path: None,
        launch_cwd: None,
        provider_id: None,
        provider_account_id: None,
        model_id: None,
        provider_selection: None,
        launch_profile_id: None,
        workspace_snapshot_id: None,
        resume_source: None,
        launch_status: None,
        failure_reason: None,
    }
}

fn claude_line(uuid: &str, kind: &str, text: &str) -> String {
    serde_json::json!({
        "type": kind, "uuid": uuid,
        "message": {"role": kind, "content": [{"type": "text", "text": text}]}
    })
    .to_string()
}

#[test]
fn reads_claude_conversation_and_follows_after_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sid.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    writeln!(file, "{}", claude_line("u1", "user", "hi")).unwrap();
    writeln!(file, "{}", claude_line("a1", "assistant", "hello")).unwrap();
    let rec = record("Claude", Some("sid"));
    let locate = |cli: &str, id: &str, cwd: Option<&str>| {
        assert_eq!((cli, id, cwd), ("claude", "sid", Some("/repo")));
        Some(path.clone())
    };

    let first = read_with_locator("pty-1", Some(&rec), &ConversationQuery::default(), locate);
    assert!(first.supported);
    assert_eq!(first.cli_tool.as_deref(), Some("claude"));
    assert_eq!(first.messages.len(), 2);
    assert_eq!(first.messages[1].id, "a1:0");
    let revision = first.revision.clone().expect("revision");

    let same = read_with_locator(
        "pty-1",
        Some(&rec),
        &ConversationQuery {
            since: Some(revision),
            after: Some("a1:0".into()),
            ..Default::default()
        },
        locate,
    );
    assert!(same.unchanged);
    assert!(same.messages.is_empty());

    writeln!(file, "{}", claude_line("u2", "user", "next")).unwrap();
    let delta = read_with_locator(
        "pty-1",
        Some(&rec),
        &ConversationQuery {
            since: first.revision.clone(),
            after: Some("a1:0".into()),
            ..Default::default()
        },
        locate,
    );
    assert!(!delta.unchanged);
    assert_eq!(delta.messages.len(), 1);
    assert_eq!(delta.messages[0].text, "next");

    let expired = read_with_locator(
        "pty-1",
        Some(&rec),
        &ConversationQuery {
            after: Some("gone".into()),
            ..Default::default()
        },
        locate,
    );
    assert_eq!(
        expired.error_code,
        Some(AgentTranscriptErrorCode::CursorExpired)
    );
}

#[test]
fn shell_and_missing_resume_are_reported_without_reading() {
    let never = |_: &str, _: &str, _: Option<&str>| -> Option<PathBuf> { panic!("no read") };
    let shell = read_with_locator(
        "pty-1",
        Some(&record("none", None)),
        &ConversationQuery::default(),
        never,
    );
    assert!(!shell.supported);
    assert_eq!(
        shell.error_code,
        Some(AgentTranscriptErrorCode::UnsupportedCli)
    );

    let pending = read_with_locator(
        "pty-1",
        Some(&record("codex", None)),
        &ConversationQuery::default(),
        never,
    );
    assert!(pending.supported);
    assert_eq!(pending.error_code, Some(AgentTranscriptErrorCode::NotFound));

    let unknown = read_with_locator("pty-1", None, &ConversationQuery::default(), never);
    assert!(!unknown.supported);
}

fn lines(raw: &str) -> Vec<String> {
    raw.lines().map(str::to_string).collect()
}

#[test]
fn parses_claude_permission_box() {
    let prompt = parse_pending_prompt(&lines(
        "╭──────────────────────────╮
│ Bash command             │
│                          │
│   rm -rf build           │
│                          │
│ Do you want to proceed?  │
│ ❯ 1. Yes                 │
│   2. Yes, and don't ask again │
│   3. No, and tell Claude what to do differently (esc) │
╰──────────────────────────╯",
    ));
    let keys: Vec<_> = prompt.options.iter().map(|o| o.key.as_str()).collect();
    assert_eq!(keys, ["1", "2", "3"]);
    assert_eq!(prompt.options[0].label, "Yes");
    assert!(prompt.text.ends_with("Do you want to proceed?"));
    assert!(prompt.text.contains("rm -rf build"));
}

#[test]
fn falls_back_to_tail_text_without_numbered_options() {
    let prompt = parse_pending_prompt(&lines("building...\n\nContinue? [Y/n]"));
    assert!(prompt.options.is_empty());
    assert_eq!(prompt.text, "building...\nContinue? [Y/n]");
    // 不从 1 开始的编号（例如列表输出）不当作选项
    let list = parse_pending_prompt(&lines("steps:\n2. build\n3. test"));
    assert!(list.options.is_empty());
}
