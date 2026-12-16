use super::*;
use tempfile::tempdir;

fn spec(workspace: &str, task: &str) -> CursorBridgeCreateSpec {
    CursorBridgeCreateSpec {
        workspace: workspace.to_string(),
        runtime_kind: Some("local".into()),
        read_only: false,
        allowed_paths: vec![format!("{workspace}/web")],
        request_id: None,
        model_id: Some("grok".into()),
        effort: None,
        task: task.to_string(),
        print: false,
    }
}

#[test]
fn isolated_does_not_write_sessions_file() {
    let dir = tempdir().unwrap();
    let service = CursorBridgeService::open(dir.path());
    let plan = service
        .plan_do(
            CursorBridgeSessionMode::Isolated,
            spec("D:/repo", "do it"),
            None,
        )
        .unwrap();
    assert!(plan.session_id.is_none());
    assert!(!dir.path().join(SESSIONS_FILE).exists());
}

#[test]
fn create_ready_continue_bumps_epoch_and_task() {
    let dir = tempdir().unwrap();
    let service = CursorBridgeService::open(dir.path());
    let created = service
        .plan_do(
            CursorBridgeSessionMode::Create,
            spec("D:/repo", "first"),
            None,
        )
        .unwrap();
    let session_id = created.session_id.clone().unwrap();
    service
        .attach_launch(&session_id, "launch-1", "pty-1")
        .unwrap();
    service.bind_resume_chat_id("launch-1", "chat-abc").unwrap();
    let continued = service
        .plan_do(
            CursorBridgeSessionMode::Continue,
            spec("D:/repo", "second"),
            Some(&session_id),
        )
        .unwrap();
    assert_ne!(continued.task_id, created.task_id);
    assert_eq!(continued.resume_chat_id.as_deref(), Some("chat-abc"));
    let stored = service.get_session(&session_id).unwrap();
    assert_eq!(stored.epoch, 2);
    assert_eq!(stored.turn_index, 2);
    assert_eq!(stored.status, CursorBridgeSessionStatus::Busy);
}

#[test]
fn request_id_replay_does_not_create_second_task() {
    let dir = tempdir().unwrap();
    let service = CursorBridgeService::open(dir.path());
    let mut first = spec("D:/repo", "first");
    first.request_id = Some("req-1".into());
    let created = service
        .plan_do(CursorBridgeSessionMode::Create, first.clone(), None)
        .unwrap();
    let session_id = created.session_id.clone().unwrap();
    service
        .bind_resume_chat_id(
            service
                .attach_launch(&session_id, "launch-1", "pty-1")
                .unwrap()
                .launch_id
                .as_deref()
                .unwrap(),
            "chat-abc",
        )
        .unwrap();
    let mut again = spec("D:/repo", "ignored");
    again.request_id = Some("req-1".into());
    let replay = service
        .plan_do(CursorBridgeSessionMode::Continue, again, Some(&session_id))
        .unwrap();
    assert!(replay.replay);
    assert_eq!(replay.task_id, created.task_id);
    assert_eq!(service.get_session(&session_id).unwrap().epoch, 1);
}

#[test]
fn continue_rejects_scope_and_workspace_expansion() {
    let dir = tempdir().unwrap();
    let service = CursorBridgeService::open(dir.path());
    let created = service
        .plan_do(
            CursorBridgeSessionMode::Create,
            spec("D:/repo", "first"),
            None,
        )
        .unwrap();
    let session_id = created.session_id.unwrap();
    let mut wider = spec("D:/repo", "second");
    wider.allowed_paths = vec!["D:/repo".into()];
    let err = service
        .plan_do(CursorBridgeSessionMode::Continue, wider, Some(&session_id))
        .unwrap_err();
    assert_eq!(err.code(), Some(error_codes::CURSOR_BRIDGE_SCOPE_EXPAND));

    let err = service
        .plan_do(
            CursorBridgeSessionMode::Continue,
            spec("D:/other", "second"),
            Some(&session_id),
        )
        .unwrap_err();
    assert_eq!(
        err.code(),
        Some(error_codes::CURSOR_BRIDGE_WORKSPACE_MISMATCH)
    );
}

#[test]
fn unknown_schema_is_rejected_without_overwrite() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(SESSIONS_FILE);
    let original = r#"{"schemaVersion":99,"sessions":[{"keep":true}]}"#;
    std::fs::write(&path, original).unwrap();
    let service = CursorBridgeService::open(dir.path());
    let err = service.list_sessions().unwrap_err();
    assert_eq!(err.code(), Some(error_codes::CURSOR_BRIDGE_UNKNOWN_SCHEMA));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn forget_requires_confirm() {
    let dir = tempdir().unwrap();
    let service = CursorBridgeService::open(dir.path());
    let created = service
        .plan_do(
            CursorBridgeSessionMode::Create,
            spec("D:/repo", "first"),
            None,
        )
        .unwrap();
    let session_id = created.session_id.unwrap();
    let err = service
        .control_session(&session_id, CursorBridgeSessionControl::Forget, false)
        .unwrap_err();
    assert_eq!(
        err.code(),
        Some(error_codes::CURSOR_BRIDGE_CONFIRM_REQUIRED)
    );
    service
        .control_session(&session_id, CursorBridgeSessionControl::Forget, true)
        .unwrap();
    assert!(service.get_session(&session_id).is_err());
}
