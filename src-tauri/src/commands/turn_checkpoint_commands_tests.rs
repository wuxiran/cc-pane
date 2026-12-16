use super::*;
use cc_panes_core::repository::{Database, HistoryRepository};

fn record(root: &Path) -> LaunchRecord {
    serde_json::from_value(serde_json::json!({
        "id": 1, "projectId": "launch-one", "projectName": "fixture",
        "projectPath": root.join("project"), "launchedAt": "2026-01-01T00:00:00Z",
        "ptySessionId": "pty-one", "cliTool": "codex", "runtimeKind": "local",
        "workspacePath": root.join("workspace"), "launchCwd": root.join("worktree"),
    }))
    .unwrap()
}

fn status(state: &str, runtime: &str) -> SessionStatusInfo {
    serde_json::from_value(serde_json::json!({
        "sessionId": "pty-one", "status": state, "runtimeKind": runtime,
        "lastOutputAt": 0, "updatedAt": 0,
    }))
    .unwrap()
}

#[test]
fn manual_recording_resolves_exact_launch_directory_before_workspace_and_project() {
    let root = tempfile::tempdir().unwrap();
    let mut launch = record(root.path());
    assert_eq!(
        recording_directory(&launch, "pty-one").unwrap(),
        root.path().join("worktree")
    );
    launch.launch_cwd = None;
    assert_eq!(
        recording_directory(&launch, "pty-one").unwrap(),
        root.path().join("workspace")
    );
    launch.workspace_path = None;
    assert_eq!(
        recording_directory(&launch, "pty-one").unwrap(),
        root.path().join("project")
    );
}

#[test]
fn manual_recording_rejects_wrong_session_remote_runtime_and_relative_paths() {
    let root = tempfile::tempdir().unwrap();
    let mut launch = record(root.path());
    assert!(recording_directory(&launch, "pty-other").is_err());
    launch.runtime_kind = "ssh".into();
    assert!(recording_directory(&launch, "pty-one").is_err());
    launch.runtime_kind = "local".into();
    launch.launch_cwd = Some("relative/worktree".into());
    assert!(recording_directory(&launch, "pty-one").is_err());
}

#[test]
fn idle_local_cli_blocks_restore_while_exited_remote_and_other_repos_do_not() {
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::new_fallback().unwrap());
    let history = LaunchHistoryService::new(Arc::new(HistoryRepository::new(db)));
    history
        .add_with_pty_session(
            "launch-one",
            "fixture",
            root.path().to_str().unwrap(),
            "pty-one",
            "codex",
            "local",
            None,
            None,
            None,
            Some(root.path().to_str().unwrap()),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
    let error =
        ensure_no_live_cli_sessions_in(vec![status("idle", "local")], &history, root.path())
            .unwrap_err();
    assert_eq!(error.code(), Some("CHECKPOINT_LIVE_CLI"));
    assert!(
        ensure_no_live_cli_sessions_in(vec![status("exited", "local")], &history, root.path())
            .is_ok()
    );
    assert!(
        ensure_no_live_cli_sessions_in(vec![status("thinking", "ssh")], &history, root.path())
            .is_ok()
    );
    let wsl = ensure_no_live_cli_sessions_in(vec![status("idle", "wsl")], &history, root.path())
        .unwrap_err();
    assert_eq!(wsl.code(), Some("CHECKPOINT_WSL_CLI"));
    assert!(
        ensure_no_live_cli_sessions_in(vec![status("exited", "wsl")], &history, root.path(),)
            .is_ok()
    );
    assert!(
        ensure_no_live_cli_sessions_in(vec![status("idle", "local")], &history, other.path())
            .is_ok()
    );
    let mut unknown = status("idle", "local");
    unknown.session_id = "unknown-session".into();
    assert!(ensure_no_live_cli_sessions_in(vec![unknown], &history, root.path()).is_err());
}
