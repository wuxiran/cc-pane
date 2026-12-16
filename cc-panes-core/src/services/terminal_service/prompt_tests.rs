use super::*;

#[test]
fn codex_prompt_reference_uses_relative_workspace_path() {
    let reference = codex_prompt_reference("codex-session-1");
    assert_eq!(
        reference,
        "Read task from '.ccpanes/.cache/prompts/codex-session-1.md' and execute it."
    );
}

#[test]
fn prepare_local_codex_prompt_writes_markdown_file() {
    let temp_dir = tempfile::tempdir().unwrap();
    let runtime_prompt = prepare_local_codex_prompt(
        temp_dir.path(),
        "session-123",
        Some("fix the failing tests"),
    )
    .unwrap();

    assert_eq!(
        runtime_prompt.as_deref(),
        Some("Read task from '.ccpanes/.cache/prompts/codex-session-123.md' and execute it.")
    );

    let prompt_path = temp_dir
        .path()
        .join(".ccpanes")
        .join(".cache")
        .join("prompts")
        .join("codex-session-123.md");
    assert_eq!(
        std::fs::read_to_string(prompt_path).unwrap(),
        "fix the failing tests"
    );
}
