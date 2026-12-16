use super::*;
use crate::models::{CreateSessionRequest, LaunchProviderSelection};

fn provenance() -> TerminalSessionProvenance {
    TerminalSessionProvenance {
        session_id: "session-1".to_string(),
        daemon_generation: 42,
        birth_nonce: "birth-1".to_string(),
        origin_instance_id: Some("app-a".to_string()),
        origin_layout_id: Some("layout-1".to_string()),
        origin_tab_id: Some("tab-1".to_string()),
        origin_terminal_pane_id: Some("leaf-1".to_string()),
        project_path: "/repo".to_string(),
        runtime_kind: "local".to_string(),
        cli_tool: "codex".to_string(),
        resume_id: Some("resume-1".to_string()),
        created_at_ms: 1,
    }
}

#[test]
fn from_creation_preserves_provider_selection_and_birth_evidence() {
    let request: CreateSessionRequest = serde_json::from_value(serde_json::json!({
        "projectPath": "/repo",
        "cols": 80,
        "rows": 24,
        "providerSelection": "explicit"
    }))
    .expect("create request");
    assert_eq!(
        request.provider_selection,
        LaunchProviderSelection::Explicit
    );

    let saved = SavedSession::from_creation(&request, &provenance()).expect("saved session");

    assert_eq!(saved.provider_selection.as_deref(), Some("explicit"));
    assert_eq!(saved.daemon_generation, Some(42));
    assert_eq!(saved.birth_nonce.as_deref(), Some("birth-1"));
    assert_eq!(saved.layout_id.as_deref(), Some("layout-1"));
    assert_eq!(saved.terminal_pane_id.as_deref(), Some("leaf-1"));
}

#[test]
fn from_creation_requires_a_complete_origin_leaf_anchor() {
    let request: CreateSessionRequest = serde_json::from_value(serde_json::json!({
        "projectPath": "/repo",
        "cols": 80,
        "rows": 24
    }))
    .expect("create request");
    let mut incomplete = provenance();
    incomplete.origin_terminal_pane_id = None;

    assert!(SavedSession::from_creation(&request, &incomplete).is_none());
}
