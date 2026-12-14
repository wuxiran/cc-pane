use super::{desktop_moves_past_window, follower, on_both};
use crate::models::spec::{SpecEntry, SpecStatus};
use crate::repository::SpecRepository;

fn entry(id: &str, status: SpecStatus) -> SpecEntry {
    SpecEntry {
        id: id.to_string(),
        project_path: "/project".to_string(),
        title: format!("Spec {id}"),
        file_name: format!("{id}.spec.md"),
        status,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    }
}

#[test]
fn spec_repository_matrix() {
    on_both(|side| {
        let repo = SpecRepository::new(side.db.clone());
        repo.insert(&entry("a", SpecStatus::Active)).unwrap();
        repo.insert(&entry("b", SpecStatus::Draft)).unwrap();
        repo.insert(&entry("c", SpecStatus::Draft)).unwrap();

        assert_eq!(
            repo.get("a").unwrap().unwrap().title,
            "Spec a",
            "{}",
            side.label
        );
        assert!(repo.get("missing").unwrap().is_none());
        assert_eq!(repo.list_by_project("/project", None).unwrap().len(), 3);
        assert_eq!(
            repo.list_by_project("/project", Some(&SpecStatus::Draft))
                .unwrap()
                .len(),
            2,
            "{}",
            side.label
        );
        assert_eq!(repo.get_active("/project").unwrap().unwrap().id, "a");

        repo.deactivate_all("/project").unwrap();
        assert!(
            repo.get_active("/project").unwrap().is_none(),
            "{}",
            side.label
        );
        assert!(repo
            .update(
                "b",
                Some("New"),
                None,
                Some(&SpecStatus::Active),
                Some("todo-1"),
                None
            )
            .unwrap());
        let b = repo.get("b").unwrap().unwrap();
        assert_eq!(b.title, "New", "{}", side.label);
        assert_eq!(b.todo_id.as_deref(), Some("todo-1"));
        assert_eq!(repo.get_active("/project").unwrap().unwrap().id, "b");
        assert!(!repo
            .update("missing", Some("x"), None, None, None, None)
            .unwrap());

        let mut called = false;
        let touched = repo.touch_then("c", |row| {
            called = true;
            assert_eq!(row.id, "c");
            Ok(())
        });
        if side.is_follower() {
            let error = touched.unwrap_err();
            assert!(error.contains("DB_FOLLOWER_SIDE_EFFECT_IN_TX"), "{error}");
            assert!(
                !called,
                "the file-writing callback must not run on a follower"
            );
            assert_eq!(
                repo.get("c").unwrap().unwrap().updated_at,
                "2026-03-15T00:00:00Z"
            );
        } else {
            assert!(touched.unwrap());
            assert!(called);
            assert_ne!(
                repo.get("c").unwrap().unwrap().updated_at,
                "2026-03-15T00:00:00Z"
            );
            // A failing callback rolls the metadata back.
            let before = repo.get("a").unwrap().unwrap().updated_at;
            let error = repo.touch_then("a", |_| Err("boom".into())).unwrap_err();
            assert_eq!(error, "boom");
            assert_eq!(repo.get("a").unwrap().unwrap().updated_at, before);
            assert!(!repo.touch_then("missing", |_| Ok(())).unwrap());
        }

        // update_then: same split as touch_then (file rename inside the transaction).
        let mut renamed = false;
        let updated = repo.update_then("b", Some("Renamed"), None, None, None, || {
            renamed = true;
            Ok(())
        });
        if side.is_follower() {
            let error = updated.unwrap_err();
            assert!(error.contains("DB_FOLLOWER_SIDE_EFFECT_IN_TX"), "{error}");
            assert!(!renamed);
            assert_eq!(repo.get("b").unwrap().unwrap().title, "New");
        } else {
            assert!(updated.unwrap());
            assert!(renamed);
            let error = repo
                .update_then("b", Some("Rolled back"), None, None, None, || {
                    Err("boom".into())
                })
                .unwrap_err();
            assert_eq!(error, "boom");
            assert!(!repo
                .update_then("missing", Some("x"), None, None, None, || Ok(()))
                .unwrap());
            // Put the title back so both sides end with the same data.
            repo.update("b", Some("New"), None, None, None, None)
                .unwrap();
        }

        // delete_with_todo: spec row and its todo go in one write transaction.
        let todos = crate::repository::TodoRepository::new(side.db.clone());
        let mut todo: crate::models::todo::TodoItem = serde_json::from_value(serde_json::json!({
            "id": "todo-d", "title": "t", "status": "todo", "priority": "medium",
            "scope": "global", "tags": [], "myDay": false, "todoType": "",
            "sortOrder": 0, "createdAt": "now", "updatedAt": "now", "subtasks": []
        }))
        .unwrap();
        todo.description = None;
        todos.insert(&todo).unwrap();
        let mut d = entry("d", SpecStatus::Draft);
        d.todo_id = Some("todo-d".into());
        repo.insert(&d).unwrap();
        let removed = repo.delete_with_todo("d").unwrap().unwrap();
        assert_eq!(removed.todo_id.as_deref(), Some("todo-d"), "{}", side.label);
        assert!(repo.get("d").unwrap().is_none(), "{}", side.label);
        assert!(todos.get("todo-d").unwrap().is_none(), "{}", side.label);
        assert!(repo.delete_with_todo("d").unwrap().is_none());

        assert!(repo.delete("c").unwrap(), "{}", side.label);
        assert!(!repo.delete("c").unwrap());
        let on_disk = SpecRepository::new(side.desktop.clone());
        assert_eq!(
            on_disk.get("b").unwrap().unwrap().title,
            "New",
            "{}",
            side.label
        );
        assert!(on_disk.get("c").unwrap().is_none(), "{}", side.label);
    });
}

#[test]
fn spec_follower_write_outside_window_writes_nothing() {
    let side = follower();
    desktop_moves_past_window(&side);
    let repo = SpecRepository::new(side.db.clone());
    let error = repo.insert(&entry("a", SpecStatus::Draft)).unwrap_err();
    assert!(error.contains("DB_SCHEMA_OUT_OF_WINDOW"), "{error}");
    let on_disk = SpecRepository::new(side.desktop.clone());
    assert!(on_disk.get("a").unwrap().is_none());
}
