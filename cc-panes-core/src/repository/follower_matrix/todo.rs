use super::on_both;
use crate::models::todo::*;
use crate::repository::TodoRepository;

fn todo(id: &str, title: &str) -> TodoItem {
    TodoItem {
        id: id.to_string(),
        title: title.to_string(),
        description: Some("desc".to_string()),
        status: TodoStatus::Todo,
        priority: TodoPriority::High,
        scope: TodoScope::Global,
        scope_ref: None,
        tags: vec!["t".to_string()],
        due_date: Some("2000-01-01T00:00:00Z".to_string()),
        my_day: false,
        my_day_date: None,
        reminder_at: Some("2000-01-01T00:00:00Z".to_string()),
        recurrence: None,
        todo_type: String::new(),
        sort_order: 3,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
        subtasks: vec![],
        issue_url: Some(format!("https://example.invalid/{id}")),
        issue_number: Some(1),
    }
}

#[test]
fn todo_repository_matrix() {
    on_both(|side| {
        let repo = TodoRepository::new(side.db.clone());
        repo.insert(&todo("a", "alpha")).unwrap();
        repo.insert(&todo("b", "beta")).unwrap();
        repo.insert_subtask(&TodoSubtask {
            id: "s1".into(),
            todo_id: "a".into(),
            title: "sub".into(),
            completed: false,
            sort_order: 0,
            created_at: "now".into(),
        })
        .unwrap();

        let got = repo.get("a").unwrap().unwrap();
        assert_eq!(got.subtasks.len(), 1, "{}", side.label);
        assert!(repo.get("missing").unwrap().is_none());
        assert_eq!(
            repo.find_id_by_issue_url("https://example.invalid/a")
                .unwrap()
                .as_deref(),
            Some("a")
        );
        let updated = repo
            .update(
                "a",
                &UpdateTodoRequest {
                    title: Some("alpha2".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(updated);
        let page = repo
            .query(&TodoQuery {
                search: Some("alpha".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.total, 1, "{}", side.label);
        assert_eq!(page.items[0].title, "alpha2");
        let stats = repo.stats(None, None).unwrap();
        assert_eq!(stats.total, 2, "{}", side.label);
        assert_eq!(stats.by_priority.get("high"), Some(&2));
        assert_eq!(stats.overdue, 2);
        let scoped = repo.stats(Some(&TodoScope::Global), None).unwrap();
        assert_eq!(scoped.overdue, 2, "{}", side.label);
        repo.reorder(&["b".into(), "a".into()]).unwrap();
        assert_eq!(repo.max_sort_order().unwrap(), 1);
        assert_eq!(
            repo.batch_update_status(&["a".into(), "b".into()], &TodoStatus::InProgress)
                .unwrap(),
            2
        );
        assert_eq!(repo.get_due_reminders("2100-01-01").unwrap().len(), 2);
        repo.add_activity("a", "created", Some("x")).unwrap();
        assert_eq!(repo.list_activities("a", 10).unwrap().len(), 1);
        assert!(repo.update_subtask("s1", None, Some(true)).unwrap());
        assert!(repo.get_subtask("s1").unwrap().unwrap().completed);
        assert_eq!(repo.max_subtask_sort_order("a").unwrap(), 0);
        repo.reorder_subtasks(&["s1".into()]).unwrap();
        assert!(repo.delete_subtask("s1").unwrap());
        assert!(repo.delete("a").unwrap());
        assert!(repo.get("a").unwrap().is_none());
        // What the follower wrote is in the file the desktop sees.
        let on_disk = TodoRepository::new(side.desktop.clone());
        assert!(on_disk.get("b").unwrap().is_some(), "{}", side.label);
    });
}
