use super::{desktop_moves_past_window, follower, on_both};
use crate::models::plan::{PlanTag, UpsertPlanRequest};
use crate::repository::PlanRepository;

fn req(archived_path: &str, project: &str, intent: &str) -> UpsertPlanRequest {
    UpsertPlanRequest {
        task_binding_id: None,
        workspace_name: Some("ws".to_string()),
        project_path: project.to_string(),
        session_id: Some("sess-1".to_string()),
        plan_path: "/tmp/plan.md".to_string(),
        archived_path: archived_path.to_string(),
        tag: PlanTag {
            intent: Some(intent.to_string()),
            tags: vec!["a".into()],
            scope: vec!["x".into()],
            risk: Some("low".into()),
            followups: None,
        },
    }
}

#[test]
fn plan_repository_matrix() {
    on_both(|side| {
        let repo = PlanRepository::new(side.db.clone());
        let id1 = repo
            .upsert(&req("/tmp/p1.md", "/proj/a", "hook plan"), 100)
            .unwrap();
        let again = repo
            .upsert(&req("/tmp/p1.md", "/proj/a", "hook plan"), 150)
            .unwrap();
        assert_eq!(id1, again, "{}: upsert dedups by archived path", side.label);
        let id2 = repo
            .upsert(&req("/tmp/p2.md", "/proj/b", "other"), 200)
            .unwrap();
        let plan = repo.get(id1).unwrap().unwrap();
        assert_eq!(plan.intent.as_deref(), Some("hook plan"), "{}", side.label);
        assert!(repo.get(9999).unwrap().is_none());

        let recent = repo
            .list_recent_by_scope(Some("ws"), "/proj/a", 10)
            .unwrap();
        assert_eq!(recent.len(), 2, "{}", side.label);
        assert_eq!(recent[0].id, id2);

        // INSERT … RETURNING through `with_statement`: only new (session, plan) pairs count.
        assert_eq!(
            repo.bump_recall("s1", &[id1, id2], 1000).unwrap(),
            2,
            "{}",
            side.label
        );
        assert_eq!(
            repo.bump_recall("s1", &[id1], 2000).unwrap(),
            0,
            "{}",
            side.label
        );
        assert_eq!(
            repo.bump_recall("s2", &[id1], 3000).unwrap(),
            1,
            "{}",
            side.label
        );
        assert_eq!(repo.bump_recall("s3", &[], 3000).unwrap(), 0);
        let plan = repo.get(id1).unwrap().unwrap();
        assert_eq!(plan.recall_count, 2, "{}", side.label);
        assert_eq!(plan.last_recalled_at, Some(3000));

        let found = repo.search(Some("ws"), "/proj/a", "hook", 10).unwrap();
        assert_eq!(found.len(), 1, "{}", side.label);
        assert_eq!(found[0].id, id1);

        repo.set_archived(id2, true).unwrap();
        assert!(repo.get(id2).unwrap().unwrap().archived, "{}", side.label);

        let on_disk = PlanRepository::new(side.desktop.clone());
        assert_eq!(
            on_disk.get(id1).unwrap().unwrap().recall_count,
            2,
            "{}",
            side.label
        );
    });
}

#[test]
fn plan_follower_write_outside_window_is_refused() {
    let side = follower();
    let repo = PlanRepository::new(side.db.clone());
    desktop_moves_past_window(&side);
    let error = repo
        .upsert(&req("/tmp/p1.md", "/proj/a", "x"), 100)
        .unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let on_disk = PlanRepository::new(side.desktop.clone());
    assert!(on_disk
        .list_recent_by_scope(Some("ws"), "/proj/a", 10)
        .unwrap()
        .is_empty());
}
