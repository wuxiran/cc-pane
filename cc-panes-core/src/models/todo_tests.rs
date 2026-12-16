use super::*;

#[test]
fn test_todo_enums_str_round_trip() {
    for status in [TodoStatus::Todo, TodoStatus::InProgress, TodoStatus::Done] {
        assert_eq!(status.as_str().parse::<TodoStatus>().unwrap(), status);
    }
    for priority in [TodoPriority::High, TodoPriority::Medium, TodoPriority::Low] {
        assert_eq!(priority.as_str().parse::<TodoPriority>().unwrap(), priority);
    }
    for scope in [
        TodoScope::Global,
        TodoScope::Workspace,
        TodoScope::Project,
        TodoScope::External,
        TodoScope::TempScript,
    ] {
        assert_eq!(scope.as_str().parse::<TodoScope>().unwrap(), scope);
    }
}

#[test]
fn test_todo_item_json_camel_case() {
    let item = TodoItem {
        id: "test-id".to_string(),
        title: "Test".to_string(),
        description: None,
        status: TodoStatus::Todo,
        priority: TodoPriority::Medium,
        scope: TodoScope::Global,
        scope_ref: None,
        tags: vec!["rust".to_string()],
        due_date: None,
        my_day: false,
        my_day_date: None,
        reminder_at: None,
        recurrence: None,
        todo_type: String::new(),
        sort_order: 0,
        created_at: "2025-01-01T00:00:00Z".to_string(),
        updated_at: "2025-01-01T00:00:00Z".to_string(),
        subtasks: vec![],
        issue_url: None,
        issue_number: None,
    };
    let json = serde_json::to_string(&item).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(value.get("createdAt").is_some());
    assert!(value.get("sortOrder").is_some());
    assert!(value.get("todoType").is_some());
    assert!(value.get("created_at").is_none());
}

#[test]
fn test_todo_query_result_serialization() {
    let result = TodoQueryResult {
        items: vec![],
        total: 0,
        has_more: false,
    };
    let json = serde_json::to_string(&result).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(value.get("hasMore").is_some());
}

#[test]
fn test_todo_enums_serde_snake_case() {
    let json = r#""in_progress""#;
    let status: TodoStatus = serde_json::from_str(json).unwrap();
    assert_eq!(status, TodoStatus::InProgress);

    let serialized = serde_json::to_string(&status).unwrap();
    assert_eq!(serialized, r#""in_progress""#);

    let scope: TodoScope = serde_json::from_str(r#""temp_script""#).unwrap();
    assert_eq!(scope, TodoScope::TempScript);
}

#[test]
fn test_subtask_serialization() {
    let subtask = TodoSubtask {
        id: "sub-1".to_string(),
        todo_id: "todo-1".to_string(),
        title: "子任务".to_string(),
        completed: false,
        sort_order: 0,
        created_at: "2025-01-01T00:00:00Z".to_string(),
    };
    let json = serde_json::to_string(&subtask).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(value.get("todoId").is_some());
    assert!(value.get("sortOrder").is_some());
}
