use super::{desktop_moves_past_window, follower, on_both};
use crate::models::ai_panel::StoredAiPanel;
use crate::repository::AiPanelRepository;

fn panel(panel_id: &str, workspace: Option<&str>, owner: Option<&str>) -> StoredAiPanel {
    StoredAiPanel {
        panel_id: panel_id.to_string(),
        workspace_name: workspace.map(str::to_string),
        project_path: Some("D:/repo".to_string()),
        title: format!("Panel {panel_id}"),
        format: "html".to_string(),
        content: "<p>hi</p>".to_string(),
        driver_name: "Worker A".to_string(),
        owner_session_id: owner.map(str::to_string),
        created_at: "2026-07-26T10:00:00Z".to_string(),
        updated_at: "2026-07-26T10:00:00Z".to_string(),
    }
}

#[test]
fn ai_panel_repository_matrix() {
    on_both(|side| {
        let repo = AiPanelRepository::new(side.db.clone());
        repo.upsert(&panel("p1", Some("beta"), Some("s1"))).unwrap();
        repo.upsert(&panel("p2", Some("alpha"), None)).unwrap();
        let mut updated = panel("p1", Some("beta"), Some("s1"));
        updated.content = "<p>second</p>".to_string();
        updated.created_at = "2099-01-01T00:00:00Z".to_string();
        repo.upsert(&updated).unwrap();

        let stored = repo.get("p1").unwrap().unwrap();
        assert_eq!(stored.content, "<p>second</p>", "{}", side.label);
        assert_eq!(stored.created_at, "2026-07-26T10:00:00Z", "{}", side.label);
        assert!(repo.get("missing").unwrap().is_none());

        let summaries = repo.list_summaries().unwrap();
        assert_eq!(summaries.len(), 2, "{}", side.label);
        assert_eq!(summaries[0].workspace_name.as_deref(), Some("alpha"));

        assert_eq!(repo.count_owned_by("s1").unwrap(), 1, "{}", side.label);
        repo.set_owner("p1", Some("s2")).unwrap();
        assert_eq!(repo.count_owned_by("s1").unwrap(), 0);
        assert_eq!(repo.count_owned_by("s2").unwrap(), 1);
        repo.set_owner("p1", None).unwrap();
        assert_eq!(repo.count_owned_by("s2").unwrap(), 0);

        assert!(repo.delete("p2").unwrap(), "{}", side.label);
        assert!(!repo.delete("p2").unwrap());
        let on_disk = AiPanelRepository::new(side.desktop.clone());
        assert!(on_disk.get("p1").unwrap().is_some(), "{}", side.label);
        assert!(on_disk.get("p2").unwrap().is_none(), "{}", side.label);
    });
}

#[test]
fn ai_panel_follower_write_outside_window_writes_nothing() {
    let side = follower();
    desktop_moves_past_window(&side);
    let repo = AiPanelRepository::new(side.db.clone());
    let error = repo.upsert(&panel("p1", None, None)).unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let on_disk = AiPanelRepository::new(side.desktop.clone());
    assert!(on_disk.get("p1").unwrap().is_none());
}
