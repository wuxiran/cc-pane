use super::*;

#[test]
fn rest_launch_records_actual_cwd_without_changing_workspace_or_project() {
    use crate::repository::{Database, HistoryRepository};
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::new(dir.path().join("history.db")).unwrap());
    let service = Arc::new(LaunchHistoryService::new(Arc::new(HistoryRepository::new(
        db,
    ))));
    let notice = record_rest_launch(
        &service,
        RestLaunchRecord {
            project_id: "launch",
            project_path: "/repo",
            launch_cwd: Some("/worktree"),
            session_id: "pty",
            cli_tool: "codex",
            runtime_kind: "local",
            wsl_distro: None,
            workspace_name: Some("workspace"),
            workspace_path: Some("/workspace"),
            provider_id: Some("provider-a"),
            provider_account_id: Some("work"),
            model_id: None,
            provider_selection: None,
            launch_profile_id: None,
            resume_id: Some("resume"),
        },
    );
    assert!(notice.is_none());
    let record = service.find_by_launch_id("launch").unwrap().unwrap();
    assert_eq!(record.project_path, "/repo");
    assert_eq!(record.workspace_path.as_deref(), Some("/workspace"));
    assert_eq!(record.launch_cwd.as_deref(), Some("/worktree"));
    assert_eq!(record.resume_session_id.as_deref(), Some("resume"));
    assert_eq!(record.provider_id.as_deref(), Some("provider-a"));
    assert_eq!(record.provider_account_id.as_deref(), Some("work"));
}

#[test]
fn merge_notice_keeps_both_sides() {
    assert_eq!(
        merge_notice(Some("runtime".into()), Some("degraded".into())),
        Some("runtime degraded".to_string())
    );
    assert_eq!(
        merge_notice(None, Some("degraded".into())),
        Some("degraded".to_string())
    );
    assert_eq!(
        merge_notice(Some("runtime".into()), None),
        Some("runtime".to_string())
    );
    assert_eq!(merge_notice(None, None), None);
}
