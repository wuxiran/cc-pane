use super::*;
use crate::repository::Database;

fn setup() -> TodoService {
    let db = Arc::new(Database::new_in_memory().expect("创建内存数据库失败"));
    let repo = Arc::new(TodoRepository::new(db));
    TodoService::new(repo)
}

#[test]
fn test_create_todo_basic() {
    let service = setup();
    let req = CreateTodoRequest {
        title: "测试任务".to_string(),
        ..Default::default()
    };
    let todo = service.create_todo(req).unwrap();
    assert_eq!(todo.title, "测试任务");
    assert_eq!(todo.status, TodoStatus::Todo);
    assert_eq!(todo.priority, TodoPriority::Medium);
    assert_eq!(todo.scope, TodoScope::Global);
}

#[test]
fn test_create_todo_empty_title_fails() {
    let service = setup();
    let req = CreateTodoRequest {
        title: "  ".to_string(),
        ..Default::default()
    };
    let err = service.create_todo(req).unwrap_err();
    assert_eq!(err.code(), Some(EC::TODO_TITLE_EMPTY));
}

#[test]
fn test_create_todo_workspace_without_ref_fails() {
    let service = setup();
    let req = CreateTodoRequest {
        title: "任务".to_string(),
        scope: Some(TodoScope::Workspace),
        scope_ref: None,
        ..Default::default()
    };
    let err = service.create_todo(req).unwrap_err();
    assert_eq!(err.code(), Some(EC::TODO_SCOPE_REF_REQUIRED));
}

#[test]
fn test_update_todo() {
    let service = setup();
    let todo = service
        .create_todo(CreateTodoRequest {
            title: "原标题".to_string(),
            ..Default::default()
        })
        .unwrap();

    let updated = service
        .update_todo(
            &todo.id,
            UpdateTodoRequest {
                title: Some("新标题".to_string()),
                status: Some(TodoStatus::InProgress),
                ..Default::default()
            },
        )
        .unwrap();

    assert_eq!(updated.title, "新标题");
    assert_eq!(updated.status, TodoStatus::InProgress);
    let activities = service.list_activities(&todo.id).unwrap();
    assert_eq!(activities[0].action, "status_changed");
    assert_eq!(activities[1].action, "created");
}

#[test]
fn test_delete_todo() {
    let service = setup();
    let todo = service
        .create_todo(CreateTodoRequest {
            title: "将删除".to_string(),
            ..Default::default()
        })
        .unwrap();

    service.delete_todo(&todo.id).unwrap();
    assert!(service.get_todo(&todo.id).unwrap().is_none());
}

#[test]
fn test_query_todos() {
    let service = setup();
    for i in 0..5 {
        service
            .create_todo(CreateTodoRequest {
                title: format!("任务 {}", i),
                ..Default::default()
            })
            .unwrap();
    }

    let result = service.query_todos(TodoQuery::default()).unwrap();
    assert_eq!(result.total, 5);
}

#[test]
fn test_subtask_lifecycle() {
    let service = setup();
    let todo = service
        .create_todo(CreateTodoRequest {
            title: "父任务".to_string(),
            ..Default::default()
        })
        .unwrap();

    // 添加
    let sub = service.add_subtask(&todo.id, "子任务1").unwrap();
    assert_eq!(sub.title, "子任务1");
    assert!(!sub.completed);

    // 切换
    let toggled = service.toggle_subtask(&sub.id).unwrap();
    assert!(toggled);

    // 再次切换
    let toggled = service.toggle_subtask(&sub.id).unwrap();
    assert!(!toggled);

    // 删除
    service.delete_subtask(&sub.id).unwrap();
}

#[test]
fn test_add_subtask_to_nonexistent_todo_fails() {
    let service = setup();
    let err = service.add_subtask("nonexistent", "子任务").unwrap_err();
    assert_eq!(err.code(), Some(EC::TODO_NOT_FOUND));
}

#[test]
fn test_batch_update_status() {
    let service = setup();
    let t1 = service
        .create_todo(CreateTodoRequest {
            title: "A".to_string(),
            ..Default::default()
        })
        .unwrap();
    let t2 = service
        .create_todo(CreateTodoRequest {
            title: "B".to_string(),
            ..Default::default()
        })
        .unwrap();

    let count = service
        .batch_update_status(vec![t1.id.clone(), t2.id.clone()], TodoStatus::Done)
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn test_get_stats() {
    let service = setup();
    service
        .create_todo(CreateTodoRequest {
            title: "A".to_string(),
            priority: Some(TodoPriority::High),
            ..Default::default()
        })
        .unwrap();
    service
        .create_todo(CreateTodoRequest {
            title: "B".to_string(),
            priority: Some(TodoPriority::Low),
            ..Default::default()
        })
        .unwrap();

    let stats = service.get_stats(None, None).unwrap();
    assert_eq!(stats.total, 2);
}

#[test]
fn test_sort_order_auto_increment() {
    let service = setup();
    let t1 = service
        .create_todo(CreateTodoRequest {
            title: "First".to_string(),
            ..Default::default()
        })
        .unwrap();
    let t2 = service
        .create_todo(CreateTodoRequest {
            title: "Second".to_string(),
            ..Default::default()
        })
        .unwrap();
    assert!(t2.sort_order > t1.sort_order);
}
