use super::*;

fn setup() -> SpecRepository {
    let db = Arc::new(Database::new_in_memory().expect("创建内存数据库失败"));
    SpecRepository::new(db)
}

#[test]
fn test_insert_and_get() {
    let repo = setup();
    let entry = SpecEntry {
        id: "spec-1".to_string(),
        project_path: "/path/to/project".to_string(),
        title: "Add dark mode".to_string(),
        file_name: "add-dark-mode.spec.md".to_string(),
        status: SpecStatus::Draft,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    };
    repo.insert(&entry).unwrap();

    let result = repo.get("spec-1").unwrap();
    assert!(result.is_some());
    let got = result.unwrap();
    assert_eq!(got.title, "Add dark mode");
    assert_eq!(got.status, SpecStatus::Draft);
}

#[test]
fn test_list_by_project() {
    let repo = setup();
    for i in 0..3 {
        repo.insert(&SpecEntry {
            id: format!("spec-{}", i),
            project_path: "/project".to_string(),
            title: format!("Spec {}", i),
            file_name: format!("spec-{}.spec.md", i),
            status: if i == 0 {
                SpecStatus::Active
            } else {
                SpecStatus::Draft
            },
            todo_id: None,
            created_at: "2026-03-15T00:00:00Z".to_string(),
            updated_at: "2026-03-15T00:00:00Z".to_string(),
            archived_at: None,
        })
        .unwrap();
    }

    let all = repo.list_by_project("/project", None).unwrap();
    assert_eq!(all.len(), 3);

    let drafts = repo
        .list_by_project("/project", Some(&SpecStatus::Draft))
        .unwrap();
    assert_eq!(drafts.len(), 2);
}

#[test]
fn test_update() {
    let repo = setup();
    repo.insert(&SpecEntry {
        id: "spec-u".to_string(),
        project_path: "/project".to_string(),
        title: "Old title".to_string(),
        file_name: "old.spec.md".to_string(),
        status: SpecStatus::Draft,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    })
    .unwrap();

    let updated = repo
        .update(
            "spec-u",
            Some("New title"),
            None,
            Some(&SpecStatus::Active),
            None,
            None,
        )
        .unwrap();
    assert!(updated);

    let got = repo.get("spec-u").unwrap().unwrap();
    assert_eq!(got.title, "New title");
    assert_eq!(got.status, SpecStatus::Active);
}

#[test]
fn test_deactivate_all() {
    let repo = setup();
    repo.insert(&SpecEntry {
        id: "spec-a".to_string(),
        project_path: "/project".to_string(),
        title: "Active spec".to_string(),
        file_name: "active.spec.md".to_string(),
        status: SpecStatus::Active,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    })
    .unwrap();

    repo.deactivate_all("/project").unwrap();
    let got = repo.get("spec-a").unwrap().unwrap();
    assert_eq!(got.status, SpecStatus::Draft);
}

#[test]
fn test_get_active() {
    let repo = setup();
    repo.insert(&SpecEntry {
        id: "spec-active".to_string(),
        project_path: "/project".to_string(),
        title: "Active".to_string(),
        file_name: "active.spec.md".to_string(),
        status: SpecStatus::Active,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    })
    .unwrap();

    let active = repo.get_active("/project").unwrap();
    assert!(active.is_some());
    assert_eq!(active.unwrap().id, "spec-active");

    let none = repo.get_active("/other").unwrap();
    assert!(none.is_none());
}

#[test]
fn test_delete() {
    let repo = setup();
    repo.insert(&SpecEntry {
        id: "spec-d".to_string(),
        project_path: "/project".to_string(),
        title: "To delete".to_string(),
        file_name: "del.spec.md".to_string(),
        status: SpecStatus::Draft,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    })
    .unwrap();

    assert!(repo.delete("spec-d").unwrap());
    assert!(repo.get("spec-d").unwrap().is_none());
}

fn insert_draft(repo: &SpecRepository, id: &str) {
    repo.insert(&SpecEntry {
        id: id.to_string(),
        project_path: "/project".to_string(),
        title: "T".to_string(),
        file_name: format!("{id}.spec.md"),
        status: SpecStatus::Draft,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    })
    .unwrap();
}

#[test]
fn touch_then_reports_a_missing_row_without_running_the_hook() {
    let repo = setup();
    let mut ran = false;
    let touched = repo
        .touch_then("missing", |_| {
            ran = true;
            Ok(())
        })
        .unwrap();
    assert!(!touched);
    assert!(!ran);
}

#[test]
fn touch_then_commits_only_after_the_hook_succeeds() {
    let repo = setup();
    insert_draft(&repo, "spec-t");
    let error = repo
        .touch_then("spec-t", |_| Err("disk full".to_string()))
        .unwrap_err();
    assert_eq!(error, "disk full");
    assert_eq!(
        repo.get("spec-t").unwrap().unwrap().updated_at,
        "2026-03-15T00:00:00Z",
        "hook failure rolls the metadata back"
    );

    let mut seen = None;
    assert!(repo
        .touch_then("spec-t", |entry| {
            seen = Some(entry.file_name.clone());
            Ok(())
        })
        .unwrap());
    assert_eq!(seen.as_deref(), Some("spec-t.spec.md"));
    assert_ne!(
        repo.get("spec-t").unwrap().unwrap().updated_at,
        "2026-03-15T00:00:00Z"
    );
}
