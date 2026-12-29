use super::*;
use crate::services::LaunchHistoryService;

fn transcript() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("config/projects/-project");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.join("session.jsonl");
    std::fs::write(&path, "").unwrap();
    (dir, path)
}

#[test]
fn source_launcher_survives_a_new_empty_resume_row_and_later_hooks() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let repo = Arc::new(HistoryRepository::new(db));
    let history = LaunchHistoryService::new(repo.clone());
    let (_dir, path) = transcript();
    let command = std::env::current_exe().unwrap().display().to_string();
    for launch in ["source", "new"] {
        let id = history
            .add_with_pty_session(
                launch, "p", "/p", launch, "claude", "local", None, None, None, None, None, None,
                None, None, None, None,
            )
            .unwrap();
        history.update_session_id(id, "session").unwrap();
    }
    assert!(repo.local_launcher("claude", "session").unwrap().is_none());
    assert!(repo
        .record_local_launcher("source", "source", "claude", &command, None)
        .unwrap());
    for file in ["other.jsonl", "session.jsonl"] {
        history
            .note_claude_transcript("source", path.with_file_name(file).to_str().unwrap())
            .unwrap();
    }
    let (_other, later) = transcript();
    history
        .note_claude_transcript("source", later.to_str().unwrap())
        .unwrap();
    let binding = repo.local_launcher("claude", "session").unwrap().unwrap();
    assert_eq!(binding.root.as_deref(), _dir.path().join("config").to_str());
    assert!(repo.local_launcher("codex", "session").unwrap().is_none());
    let selected = prepare(binding, CliTool::Claude, "session").unwrap();
    assert_eq!(selected.command.as_deref().unwrap_or("current"), command);
    assert_eq!(selected.root, None);
}

#[test]
fn unavailable_launcher_falls_back_and_restores_only_claude_config() {
    let (dir, _) = transcript();
    let root = dir.path().join("config").display().to_string();
    let command = dir.path().join("wrapper");
    for exists in [false, true] {
        if exists {
            std::fs::write(&command, "").unwrap();
        }
        for cli in [CliTool::Claude, CliTool::Codex] {
            let binding = prepare(
                LauncherBinding {
                    command: Some(command.display().to_string()),
                    root: Some(root.clone()),
                },
                cli,
                "session",
            )
            .unwrap();
            assert_eq!(binding.command.as_deref().unwrap_or("current"), "current");
            let mut env = HashMap::new();
            let mut remove = vec!["CLAUDE_CONFIG_DIR".into()];
            apply_root(&binding, &mut env, &mut remove);
            assert_eq!(
                env.get("CLAUDE_CONFIG_DIR"),
                (cli == CliTool::Claude).then_some(&root)
            );
            assert_eq!(remove.is_empty(), cli == CliTool::Claude);
        }
    }
}

#[test]
fn missing_transcript_names_id_root_and_original_launcher() {
    let (dir, _) = transcript();
    let root = dir.path().join("config").display().to_string();
    let message = prepare(
        LauncherBinding {
            command: Some("original".into()),
            root: Some(root.clone()),
        },
        CliTool::Claude,
        "missing-id",
    )
    .unwrap_err()
    .to_string();
    assert!(
        message.contains("missing-id.jsonl")
            && message.contains(&root)
            && message.contains("original")
    );
    assert_eq!(
        prepare(LauncherBinding::default(), CliTool::Claude, "legacy").unwrap(),
        LauncherBinding::default()
    );
}

#[test]
fn preflight_failure_is_scoped_to_the_new_attempt() {
    let db = Arc::new(Database::new_in_memory().unwrap());
    let repo = HistoryRepository::new(db);
    repo.add_with_pty_session(
        "source", "p", "/p", "p1", "claude", "local", None, None, None, None, None, None, None,
        None, None, None,
    )
    .unwrap();
    repo.add(
        "existing", "p", "/p", "claude", "local", None, None, None, None, None, None, None, None,
        None, None,
    )
    .unwrap();
    for launch in ["source", "existing", "background"] {
        repo.record_preflight_failure(launch, "/p", "r1").unwrap();
        let row = repo.find_by_launch_id(launch).unwrap().unwrap();
        if launch == "source" {
            assert_eq!(row.launch_status, None);
        } else {
            assert_eq!(row.launch_status.as_deref(), Some("failed"));
            assert_eq!(row.resume_session_id.as_deref(), Some("r1"));
            assert!(row.failure_reason.unwrap().contains("transcript-missing"));
        }
    }
}
