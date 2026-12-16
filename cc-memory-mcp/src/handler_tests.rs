use super::*;
use cc_memory::db::MemoryDatabase;

fn create_test_handler() -> ToolHandler {
    let db = MemoryDatabase::new_memory().unwrap();
    let repo = MemoryRepository::new(db);
    let db2 = MemoryDatabase::new_memory().unwrap();
    let repo2 = MemoryRepository::new(db2);
    let service = MemoryService::new(repo);
    ToolHandler::new(
        service,
        repo2,
        Some("/test/project".to_string()),
        Some("test-workspace".to_string()),
    )
}

#[test]
fn test_get_tools_returns_five_tools() {
    let handler = create_test_handler();
    let tools = handler.get_tools();
    assert_eq!(tools.len(), 5);

    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert!(names.contains(&"memory_add"));
    assert!(names.contains(&"memory_search"));
    assert!(names.contains(&"memory_update"));
    assert!(names.contains(&"memory_delete"));
    assert!(names.contains(&"memory_daily_report"));
}

#[test]
fn test_handle_unknown_tool() {
    let handler = create_test_handler();
    let result = handler.handle_tool_call("unknown_tool", &serde_json::json!({}));
    assert_eq!(result.is_error, Some(true));
    assert!(result.content[0].text.contains("Unknown tool"));
}

#[test]
fn test_handle_tool_call_missing_required_args() {
    let handler = create_test_handler();
    // (工具, 参数, 错误信息须提及的字段)
    let cases = [
        (
            "memory_add",
            serde_json::json!({"content": "test content"}),
            "title",
        ),
        (
            "memory_add",
            serde_json::json!({"title": "test"}),
            "content",
        ),
        (
            "memory_update",
            serde_json::json!({"title": "new title"}),
            "id",
        ),
        ("memory_delete", serde_json::json!({}), "id"),
        ("memory_daily_report", serde_json::json!({}), "date"),
    ];
    for (tool, args, field) in cases {
        let result = handler.handle_tool_call(tool, &args);
        assert_eq!(result.is_error, Some(true), "{tool} {args}");
        assert!(result.content[0].text.contains(field), "{tool} {args}");
    }
}

#[test]
fn test_handle_memory_search_empty() {
    let handler = create_test_handler();
    let result = handler.handle_tool_call("memory_search", &serde_json::json!({}));
    assert!(result.is_error.is_none());
    assert!(result.content[0].text.contains("No memories found"));
}

#[test]
fn test_format_search_results_empty() {
    let result = MemoryQueryResult {
        items: vec![],
        total: 0,
        has_more: false,
    };
    let output = format_search_results(&result);
    assert!(output.contains("Found 0 memories"));
}
