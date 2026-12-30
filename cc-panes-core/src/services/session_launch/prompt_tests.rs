use super::*;

#[test]
fn launch_prompt_selection_defers_only_in_process_multiline_text() {
    let multiline = prepare_launch_prompt(
        "/tmp/project",
        "task",
        Some("first\nsecond".to_string()),
        TerminalBackendKind::InProcess,
        false,
    );
    assert_eq!(multiline.initial_prompt, None);
    assert_eq!(multiline.deferred_prompt.as_deref(), Some("first\nsecond"));

    let single_line = prepare_launch_prompt(
        "/tmp/project",
        "task",
        Some("single line".to_string()),
        TerminalBackendKind::InProcess,
        false,
    );
    assert_eq!(single_line.initial_prompt.as_deref(), Some("single line"));
    assert_eq!(single_line.deferred_prompt, None);

    let daemon = prepare_launch_prompt(
        "/tmp/project",
        "task",
        Some("first\nsecond".to_string()),
        TerminalBackendKind::Daemon,
        false,
    );
    assert_eq!(daemon.initial_prompt.as_deref(), Some("first\nsecond"));
    assert_eq!(daemon.deferred_prompt, None);
}

#[test]
fn launch_prompt_selection_never_pastes_when_cli_requires_launch_arg() {
    let delivery = prepare_launch_prompt(
        "/tmp/project",
        "task",
        Some("first\nsecond".to_string()),
        TerminalBackendKind::InProcess,
        true,
    );
    assert_eq!(delivery.initial_prompt.as_deref(), Some("first\nsecond"));
    assert_eq!(delivery.deferred_prompt, None);
}

#[test]
fn launch_prompt_selection_keeps_long_prompt_externalization() {
    let project = tempfile::tempdir().expect("create project dir");
    let prompt = format!("first line\n{}", "x".repeat(PROMPT_FILE_THRESHOLD));

    let delivery = prepare_launch_prompt(
        project.path().to_str().expect("project path"),
        "long-task",
        Some(prompt.clone()),
        TerminalBackendKind::InProcess,
        false,
    );

    assert_eq!(delivery.deferred_prompt, None);
    assert!(delivery
        .initial_prompt
        .as_deref()
        .is_some_and(|text| text.starts_with("Read the detailed task description")));
    let prompt_file = project
        .path()
        .join(".ccpanes")
        .join(".cache")
        .join("prompts")
        .join("long-task.md");
    assert_eq!(std::fs::read_to_string(prompt_file).unwrap(), prompt);
}
