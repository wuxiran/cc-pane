use super::*;

fn setup() -> TodoRepository {
    let db = Arc::new(Database::new_in_memory().expect("创建内存数据库失败"));
    TodoRepository::new(db)
}

fn make_todo(title: &str) -> TodoItem {
    TodoItem {
        id: uuid::Uuid::new_v4().to_string(),
        title: title.to_string(),
        description: Some("desc".to_string()),
        status: TodoStatus::Todo,
        priority: TodoPriority::Medium,
        scope: TodoScope::Global,
        scope_ref: None,
        tags: vec!["test".to_string()],
        due_date: None,
        my_day: false,
        my_day_date: None,
        reminder_at: None,
        recurrence: None,
        todo_type: String::new(),
        sort_order: 0,
        created_at: chrono::Utc::now().to_rfc3339(),
        updated_at: chrono::Utc::now().to_rfc3339(),
        subtasks: vec![],
        issue_url: None,
        issue_number: None,
    }
}

#[test]
fn test_insert_and_get() {
    let repo = setup();
    let todo = make_todo("测试任务");
    repo.insert(&todo).unwrap();

    let found = repo.get(&todo.id).unwrap().unwrap();
    assert_eq!(found.title, "测试任务");
    assert_eq!(found.tags, vec!["test"]);
    assert_eq!(found.status, TodoStatus::Todo);
}

#[test]
fn test_update() {
    let repo = setup();
    let todo = make_todo("原标题");
    repo.insert(&todo).unwrap();

    let req = UpdateTodoRequest {
        title: Some("新标题".to_string()),
        status: Some(TodoStatus::InProgress),
        ..Default::default()
    };
    let updated = repo.update(&todo.id, &req).unwrap();
    assert!(updated);

    let found = repo.get(&todo.id).unwrap().unwrap();
    assert_eq!(found.title, "新标题");
    assert_eq!(found.status, TodoStatus::InProgress);
}

#[test]
fn test_delete() {
    let repo = setup();
    let todo = make_todo("将被删除");
    repo.insert(&todo).unwrap();

    let deleted = repo.delete(&todo.id).unwrap();
    assert!(deleted);

    let found = repo.get(&todo.id).unwrap();
    assert!(found.is_none());
}

#[test]
fn test_query_basic() {
    let repo = setup();
    for i in 0..5 {
        let mut todo = make_todo(&format!("任务 {}", i));
        todo.sort_order = i;
        repo.insert(&todo).unwrap();
    }

    let result = repo.query(&TodoQuery::default()).unwrap();
    assert_eq!(result.total, 5);
    assert_eq!(result.items.len(), 5);
    assert!(!result.has_more);
}

#[test]
fn test_query_with_filter() {
    let repo = setup();
    let mut t1 = make_todo("高优先级");
    t1.priority = TodoPriority::High;
    repo.insert(&t1).unwrap();

    let mut t2 = make_todo("低优先级");
    t2.priority = TodoPriority::Low;
    repo.insert(&t2).unwrap();

    let result = repo
        .query(&TodoQuery {
            priority: Some(TodoPriority::High),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.items[0].title, "高优先级");
}

#[test]
fn test_query_with_search() {
    let repo = setup();
    let t1 = make_todo("修复登录 Bug");
    repo.insert(&t1).unwrap();
    let t2 = make_todo("添加新功能");
    repo.insert(&t2).unwrap();

    let result = repo
        .query(&TodoQuery {
            search: Some("登录".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.items[0].title, "修复登录 Bug");
}

#[test]
fn test_query_inbox_excludes_planned_and_completed_items() {
    let repo = setup();
    let inbox = make_todo("待整理");
    repo.insert(&inbox).unwrap();

    let mut scheduled = make_todo("今天处理");
    scheduled.my_day = true;
    scheduled.my_day_date = Some(chrono::Local::now().format("%Y-%m-%d").to_string());
    repo.insert(&scheduled).unwrap();

    let mut dated = make_todo("已安排日期");
    dated.due_date = Some("2099-01-01T00:00:00Z".to_string());
    repo.insert(&dated).unwrap();

    let mut done = make_todo("已完成");
    done.status = TodoStatus::Done;
    repo.insert(&done).unwrap();

    let result = repo
        .query(&TodoQuery {
            inbox: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].id, inbox.id);
}

#[test]
fn test_query_exclude_todo_type_keeps_empty_and_null_types() {
    let repo = setup();
    // 空串 type（默认值）
    let plain = make_todo("普通任务");
    repo.insert(&plain).unwrap();
    // ai-work-item type
    let mut ai = make_todo("AI 工作项");
    ai.todo_type = "ai-work-item".to_string();
    repo.insert(&ai).unwrap();
    // 其他非空 type
    let mut spec = make_todo("Spec 任务");
    spec.todo_type = "spec".to_string();
    repo.insert(&spec).unwrap();
    // NULL type（历史行可能出现，insert 路径写不出来，用 SQL 制造）
    let nulled = make_todo("NULL 类型");
    repo.insert(&nulled).unwrap();
    {
        let conn = repo.db.connection().unwrap();
        conn.execute(
            "UPDATE todos SET todo_type = NULL WHERE id = ?1",
            params![nulled.id],
        )
        .unwrap();
    }

    let result = repo
        .query(&TodoQuery {
            exclude_todo_type: Some("ai-work-item".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.total, 3);
    let ids: Vec<&str> = result.items.iter().map(|t| t.id.as_str()).collect();
    assert!(ids.contains(&plain.id.as_str()));
    assert!(ids.contains(&spec.id.as_str()));
    assert!(ids.contains(&nulled.id.as_str()));
    assert!(!ids.contains(&ai.id.as_str()));
}

#[test]
fn test_query_by_todo_type_exact_match() {
    let repo = setup();
    let plain = make_todo("普通任务");
    repo.insert(&plain).unwrap();
    let mut ai = make_todo("AI 工作项");
    ai.todo_type = "ai-work-item".to_string();
    repo.insert(&ai).unwrap();

    let result = repo
        .query(&TodoQuery {
            todo_type: Some("ai-work-item".to_string()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.items[0].id, ai.id);
}

#[test]
fn test_update_tags_and_todo_type() {
    let repo = setup();
    let todo = make_todo("改 tags 与类型");
    repo.insert(&todo).unwrap();

    let req = UpdateTodoRequest {
        tags: Some(vec!["ai-work-item".to_string(), "cluster-1".to_string()]),
        todo_type: Some("ai-work-item".to_string()),
        ..Default::default()
    };
    assert!(repo.update(&todo.id, &req).unwrap());

    let found = repo.get(&todo.id).unwrap().unwrap();
    assert_eq!(found.tags, vec!["ai-work-item", "cluster-1"]);
    assert_eq!(found.todo_type, "ai-work-item");
}

#[test]
fn test_query_overdue_excludes_completed_items() {
    let repo = setup();
    let mut overdue = make_todo("已逾期");
    overdue.due_date = Some("2020-01-01T00:00:00Z".to_string());
    repo.insert(&overdue).unwrap();

    let mut completed = make_todo("已完成但过期");
    completed.due_date = Some("2020-01-01T00:00:00Z".to_string());
    completed.status = TodoStatus::Done;
    repo.insert(&completed).unwrap();

    let result = repo
        .query(&TodoQuery {
            overdue: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.items.len(), 1);
    assert_eq!(result.items[0].id, overdue.id);
}

#[test]
fn test_activity_records_are_listed_newest_first() {
    let repo = setup();
    let todo = make_todo("活动任务");
    repo.insert(&todo).unwrap();
    repo.add_activity(&todo.id, "created", None).unwrap();
    repo.add_activity(&todo.id, "updated", Some("title"))
        .unwrap();

    let activities = repo.list_activities(&todo.id, 50).unwrap();
    assert_eq!(activities.len(), 2);
    assert_eq!(activities[0].action, "updated");
    assert_eq!(activities[1].action, "created");
}

#[test]
fn test_query_pagination() {
    let repo = setup();
    for i in 0..10 {
        let mut todo = make_todo(&format!("任务 {}", i));
        todo.sort_order = i;
        repo.insert(&todo).unwrap();
    }

    let result = repo
        .query(&TodoQuery {
            limit: Some(3),
            offset: Some(0),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(result.total, 10);
    assert_eq!(result.items.len(), 3);
    assert!(result.has_more);
}

#[test]
fn test_reorder() {
    let repo = setup();
    let t1 = make_todo("A");
    let t2 = make_todo("B");
    let t3 = make_todo("C");
    repo.insert(&t1).unwrap();
    repo.insert(&t2).unwrap();
    repo.insert(&t3).unwrap();

    repo.reorder(&[t3.id.clone(), t1.id.clone(), t2.id.clone()])
        .unwrap();

    let result = repo.query(&TodoQuery::default()).unwrap();
    assert_eq!(result.items[0].title, "C");
    assert_eq!(result.items[1].title, "A");
    assert_eq!(result.items[2].title, "B");
}

#[test]
fn test_batch_update_status() {
    let repo = setup();
    let t1 = make_todo("任务1");
    let t2 = make_todo("任务2");
    repo.insert(&t1).unwrap();
    repo.insert(&t2).unwrap();

    let count = repo
        .batch_update_status(&[t1.id.clone(), t2.id.clone()], &TodoStatus::Done)
        .unwrap();
    assert_eq!(count, 2);

    let found1 = repo.get(&t1.id).unwrap().unwrap();
    assert_eq!(found1.status, TodoStatus::Done);
}

#[test]
fn test_subtask_crud() {
    let repo = setup();
    let todo = make_todo("父任务");
    repo.insert(&todo).unwrap();

    let subtask = TodoSubtask {
        id: uuid::Uuid::new_v4().to_string(),
        todo_id: todo.id.clone(),
        title: "子任务1".to_string(),
        completed: false,
        sort_order: 0,
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    repo.insert_subtask(&subtask).unwrap();

    let subtasks = repo.list_subtasks(&todo.id).unwrap();
    assert_eq!(subtasks.len(), 1);
    assert_eq!(subtasks[0].title, "子任务1");
    assert!(!subtasks[0].completed);

    // 更新
    repo.update_subtask(&subtask.id, None, Some(true)).unwrap();
    let subtasks = repo.list_subtasks(&todo.id).unwrap();
    assert!(subtasks[0].completed);

    // 删除
    repo.delete_subtask(&subtask.id).unwrap();
    let subtasks = repo.list_subtasks(&todo.id).unwrap();
    assert!(subtasks.is_empty());
}

#[test]
fn test_get_with_subtasks() {
    let repo = setup();
    let todo = make_todo("有子任务的");
    repo.insert(&todo).unwrap();

    for i in 0..3 {
        let subtask = TodoSubtask {
            id: uuid::Uuid::new_v4().to_string(),
            todo_id: todo.id.clone(),
            title: format!("子任务 {}", i),
            completed: false,
            sort_order: i,
            created_at: chrono::Utc::now().to_rfc3339(),
        };
        repo.insert_subtask(&subtask).unwrap();
    }

    let found = repo.get(&todo.id).unwrap().unwrap();
    assert_eq!(found.subtasks.len(), 3);
}

#[test]
fn test_stats() {
    let repo = setup();
    let mut t1 = make_todo("A");
    t1.status = TodoStatus::Todo;
    t1.priority = TodoPriority::High;
    repo.insert(&t1).unwrap();

    let mut t2 = make_todo("B");
    t2.status = TodoStatus::Done;
    t2.priority = TodoPriority::Low;
    repo.insert(&t2).unwrap();

    let stats = repo.stats(None, None).unwrap();
    assert_eq!(stats.total, 2);
    assert_eq!(*stats.by_status.get("todo").unwrap_or(&0), 1);
    assert_eq!(*stats.by_status.get("done").unwrap_or(&0), 1);
}

#[test]
fn test_delete_cascades_subtasks() {
    let repo = setup();
    let todo = make_todo("将被级联删除");
    repo.insert(&todo).unwrap();

    let subtask = TodoSubtask {
        id: uuid::Uuid::new_v4().to_string(),
        todo_id: todo.id.clone(),
        title: "子任务".to_string(),
        completed: false,
        sort_order: 0,
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    repo.insert_subtask(&subtask).unwrap();

    repo.delete(&todo.id).unwrap();
    let subtasks = repo.list_subtasks(&todo.id).unwrap();
    assert!(subtasks.is_empty());
}

#[test]
fn test_max_sort_order() {
    let repo = setup();
    assert_eq!(repo.max_sort_order().unwrap(), 0);

    let mut t1 = make_todo("A");
    t1.sort_order = 5;
    repo.insert(&t1).unwrap();

    let mut t2 = make_todo("B");
    t2.sort_order = 10;
    repo.insert(&t2).unwrap();

    assert_eq!(repo.max_sort_order().unwrap(), 10);
}

#[test]
fn test_issue_link_round_trip_and_unique() {
    let repo = setup();
    let mut todo = make_todo("issue");
    todo.issue_url = Some("https://github.com/o/r/issues/7".to_string());
    todo.issue_number = Some(7);
    repo.insert(&todo).unwrap();

    let found = repo.get(&todo.id).unwrap().unwrap();
    assert_eq!(found.issue_number, Some(7));
    assert_eq!(
        repo.find_id_by_issue_url("https://github.com/o/r/issues/7")
            .unwrap()
            .as_deref(),
        Some(todo.id.as_str())
    );
    assert_eq!(repo.find_id_by_issue_url("https://x/1").unwrap(), None);

    let mut duplicate = make_todo("dup");
    duplicate.issue_url = todo.issue_url.clone();
    assert!(repo.insert(&duplicate).is_err(), "issue_url is unique");
    // 未关联 issue 的任务不受唯一约束影响。
    repo.insert(&make_todo("plain-1")).unwrap();
    repo.insert(&make_todo("plain-2")).unwrap();
}
