use super::*;
use crate::models::cursor_bridge::CursorBridgeSessionMode;
use crate::services::cursor_bridge_service::CursorBridgeCreateSpec;
use tempfile::TempDir;

fn hub() -> (TempDir, CursorBridgeHub) {
    let tmp = TempDir::new().unwrap();
    let paths = AppPaths::new(Some(tmp.path().to_string_lossy().to_string()));
    (tmp, CursorBridgeHub::new(Arc::new(paths)))
}

fn spec(task: &str) -> CursorBridgeCreateSpec {
    CursorBridgeCreateSpec {
        workspace: "D:/repo".into(),
        runtime_kind: None,
        read_only: true,
        allowed_paths: vec![],
        request_id: None,
        model_id: None,
        effort: None,
        task: task.into(),
        print: false,
    }
}

#[test]
fn per_workspace_registries_are_isolated_and_shared_per_name() {
    let (tmp, hub) = hub();
    let alpha = hub.for_workspace("alpha").unwrap();
    let beta = hub.for_workspace("beta").unwrap();
    assert!(Arc::ptr_eq(&alpha, &hub.for_workspace("alpha").unwrap()));
    assert!(!Arc::ptr_eq(&alpha, &beta));

    alpha
        .plan_do(CursorBridgeSessionMode::Create, spec("a"), None)
        .unwrap();
    assert_eq!(alpha.list_sessions().unwrap().len(), 1);
    assert!(beta.list_sessions().unwrap().is_empty());
    assert!(tmp
        .path()
        .join("workspaces/alpha/cursor-bridge/sessions-v1.json")
        .is_file());
    assert!(hub.for_workspace("../x").is_err());
}

#[test]
fn current_workspace_roundtrips_and_starts_empty() {
    let (_tmp, hub) = hub();
    assert!(hub.current_workspace().is_none());
    hub.set_current_workspace("alpha").unwrap();
    assert_eq!(hub.current_workspace().as_deref(), Some("alpha"));
    assert!(hub.set_current_workspace("  ").is_err());
}

#[test]
fn bind_resume_chat_id_searches_every_registry_including_legacy() {
    let (_tmp, hub) = hub();
    let beta = hub.for_workspace("beta").unwrap();
    let created = beta
        .plan_do(CursorBridgeSessionMode::Create, spec("b"), None)
        .unwrap();
    let session_id = created.session_id.unwrap();
    beta.attach_launch(&session_id, "launch-beta", "pty-1")
        .unwrap();
    // 另一个工作空间和 legacy 都有登记簿，但只有 beta 持有该 launch
    hub.for_workspace("alpha")
        .unwrap()
        .plan_do(CursorBridgeSessionMode::Create, spec("a"), None)
        .unwrap();
    hub.legacy()
        .plan_do(CursorBridgeSessionMode::Create, spec("l"), None)
        .unwrap();

    let bound = hub
        .bind_resume_chat_id("launch-beta", "chat-42")
        .unwrap()
        .expect("bound");
    assert_eq!(bound.session_id, session_id);
    assert_eq!(bound.resume_chat_id.as_deref(), Some("chat-42"));
    assert!(hub
        .bind_resume_chat_id("launch-unknown", "chat-x")
        .unwrap()
        .is_none());
}
