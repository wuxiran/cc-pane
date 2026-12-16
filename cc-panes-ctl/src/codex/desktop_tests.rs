use super::*;
use clap::Parser;

#[test]
fn handoff_requires_exactly_one_prompt_source() {
    for args in [
        vec!["ctl", "codex", "handoff"],
        vec![
            "ctl",
            "codex",
            "handoff",
            "--prompt",
            "x",
            "--prompt-file",
            "file",
        ],
    ] {
        assert!(crate::cli::Cli::try_parse_from(args).is_err());
    }
    assert!(crate::cli::Cli::try_parse_from([
        "ctl",
        "--json",
        "codex",
        "handoff",
        "--prompt-file",
        "task.txt",
        "--dry-run"
    ])
    .is_ok());
}

#[test]
fn task_files_preserve_multiline_shell_characters_and_reject_empty_or_oversized_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("任务.txt");
    let text = "Review `literal` and $(do-not-run)\n保留 # & % ?";
    std::fs::write(&path, text).unwrap();
    let mut args = HandoffArgs {
        prompt: None,
        prompt_file: Some(path.clone()),
        cwd: dir.path().into(),
        dry_run: true,
    };
    assert_eq!(load_prompt(&args).unwrap(), text);
    std::fs::write(&path, vec![b'x'; MAX_DESKTOP_PROMPT_BYTES + 1]).unwrap();
    assert!(load_prompt(&args).is_err());
    args.prompt_file = None;
    args.prompt = Some(" \n\t".into());
    assert!(load_prompt(&args).is_err());
}
