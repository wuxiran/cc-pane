use super::*;

fn panel(panel_id: &str, workspace: Option<&str>, owner: Option<&str>) -> StoredAiPanel {
    StoredAiPanel {
        panel_id: panel_id.to_string(),
        workspace_name: workspace.map(str::to_string),
        project_path: Some("D:/repo".to_string()),
        title: format!("Panel {}", panel_id),
        format: "html".to_string(),
        content: "<p>hi</p>".to_string(),
        driver_name: "Worker A".to_string(),
        owner_session_id: owner.map(str::to_string),
        created_at: "2026-07-26T10:00:00Z".to_string(),
        updated_at: "2026-07-26T10:00:00Z".to_string(),
    }
}

fn repo() -> AiPanelRepository {
    AiPanelRepository::new(Arc::new(Database::new_in_memory().expect("in-memory db")))
}

#[test]
fn upsert_preserves_created_at_while_refreshing_content() {
    let repo = repo();
    repo.upsert(&panel("p1", Some("ws"), Some("s1"))).unwrap();

    let mut updated = panel("p1", Some("ws"), Some("s1"));
    updated.content = "<p>second</p>".to_string();
    updated.created_at = "2099-01-01T00:00:00Z".to_string();
    updated.updated_at = "2026-07-26T11:00:00Z".to_string();
    repo.upsert(&updated).unwrap();

    let stored = repo.get("p1").unwrap().expect("panel exists");
    assert_eq!(stored.content, "<p>second</p>");
    assert_eq!(stored.updated_at, "2026-07-26T11:00:00Z");
    // 首次插入的 created_at 不该被后续更新覆盖
    assert_eq!(stored.created_at, "2026-07-26T10:00:00Z");
}

#[test]
fn summaries_group_by_workspace_and_omit_content() {
    let repo = repo();
    repo.upsert(&panel("p1", Some("beta"), None)).unwrap();
    repo.upsert(&panel("p2", Some("alpha"), None)).unwrap();
    repo.upsert(&panel("p3", None, None)).unwrap();

    let summaries = repo.list_summaries().unwrap();
    let order: Vec<_> = summaries.iter().map(|s| s.workspace_name.clone()).collect();
    assert_eq!(
        order,
        vec![
            Some("alpha".to_string()),
            Some("beta".to_string()),
            None, // 未归类固定排最后
        ]
    );
    assert_eq!(summaries[0].content_bytes, "<p>hi</p>".len() as i64);
}

#[test]
fn ownership_can_be_transferred_and_released() {
    let repo = repo();
    repo.upsert(&panel("p1", Some("ws"), Some("s1"))).unwrap();
    assert_eq!(repo.count_owned_by("s1").unwrap(), 1);

    repo.set_owner("p1", Some("s2")).unwrap();
    assert_eq!(repo.count_owned_by("s1").unwrap(), 0);
    assert_eq!(repo.count_owned_by("s2").unwrap(), 1);

    repo.set_owner("p1", None).unwrap();
    assert_eq!(repo.count_owned_by("s2").unwrap(), 0);
    assert!(repo.get("p1").unwrap().unwrap().owner_session_id.is_none());
}

#[test]
fn delete_reports_whether_a_row_was_removed() {
    let repo = repo();
    repo.upsert(&panel("p1", Some("ws"), None)).unwrap();

    assert!(repo.delete("p1").unwrap());
    assert!(!repo.delete("p1").unwrap());
    assert!(repo.get("p1").unwrap().is_none());
}
