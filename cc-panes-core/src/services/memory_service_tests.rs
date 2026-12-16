use super::*;

fn setup() -> MemoryService {
    MemoryService::new_memory().expect("Failed to create in-memory MemoryService")
}

#[test]
fn test_store_and_get() {
    let service = setup();
    let req = StoreMemoryRequest {
        title: "Test Memory".to_string(),
        content: "Test content".to_string(),
        scope: Some(MemoryScope::Global),
        ..Default::default()
    };

    let memory = service.store(req).unwrap();
    assert_eq!(memory.title, "Test Memory");

    let found = service.get(&memory.id).unwrap();
    assert!(found.is_some());
    assert_eq!(found.unwrap().title, "Test Memory");
}

#[test]
fn test_search() {
    let service = setup();
    let req = StoreMemoryRequest {
        title: "Searchable Item".to_string(),
        content: "Unique content for search test".to_string(),
        scope: Some(MemoryScope::Global),
        ..Default::default()
    };
    service.store(req).unwrap();

    let query = MemoryQuery {
        search: Some("Searchable".to_string()),
        ..Default::default()
    };
    let result = service.search(query).unwrap();
    assert!(!result.items.is_empty());
}

#[test]
fn test_update_and_delete() {
    let service = setup();
    let req = StoreMemoryRequest {
        title: "To Update".to_string(),
        content: "Original".to_string(),
        scope: Some(MemoryScope::Global),
        ..Default::default()
    };
    let memory = service.store(req).unwrap();

    let update_req = UpdateMemoryRequest {
        title: Some("Updated Title".to_string()),
        ..Default::default()
    };
    let updated = service.update(&memory.id, update_req).unwrap();
    assert!(updated);

    let deleted = service.delete(&memory.id).unwrap();
    assert!(deleted);

    let found = service.get(&memory.id).unwrap();
    assert!(found.is_none());
}

#[test]
fn test_list_and_stats() {
    let service = setup();

    // 创建几条 Memory
    for i in 0..3 {
        let req = StoreMemoryRequest {
            title: format!("Memory {}", i),
            content: format!("Content {}", i),
            scope: Some(MemoryScope::Global),
            ..Default::default()
        };
        service.store(req).unwrap();
    }

    let result = service.list(None, None, None, None, None).unwrap();
    assert_eq!(result.total, 3);

    let stats = service.stats(None, None).unwrap();
    assert_eq!(stats.total, 3);
}

#[test]
fn test_format_for_injection() {
    let service = setup();
    let req = StoreMemoryRequest {
        title: "Inject Me".to_string(),
        content: "Important context".to_string(),
        scope: Some(MemoryScope::Global),
        ..Default::default()
    };
    let memory = service.store(req).unwrap();

    let md = service
        .format_for_injection(std::slice::from_ref(&memory.id))
        .unwrap();
    assert!(md.contains("Inject Me"));
    assert!(md.contains("Important context"));
}

#[test]
fn test_prepare_session_context_empty() {
    let service = setup();
    let result = service
        .prepare_session_context("/nonexistent/path", &[])
        .unwrap();
    assert!(result.is_empty());
}

#[test]
fn test_recall_for_session_start_prefers_scoped_memories() {
    let service = setup();

    service
        .store(StoreMemoryRequest {
            title: "Project Decision".to_string(),
            content: "Use the project-specific launch chain.".to_string(),
            scope: Some(MemoryScope::Project),
            category: Some(MemoryCategory::Decision),
            importance: Some(5),
            project_path: Some("/repo".to_string()),
            ..Default::default()
        })
        .unwrap();
    service
        .store(StoreMemoryRequest {
            title: "Workspace Pattern".to_string(),
            content: "Keep workspace tasks scoped.".to_string(),
            scope: Some(MemoryScope::Workspace),
            category: Some(MemoryCategory::Pattern),
            importance: Some(4),
            workspace_name: Some("cc-book".to_string()),
            ..Default::default()
        })
        .unwrap();
    service
        .store(StoreMemoryRequest {
            title: "Low Importance".to_string(),
            content: "Should not be recalled.".to_string(),
            scope: Some(MemoryScope::Global),
            importance: Some(2),
            ..Default::default()
        })
        .unwrap();

    let memories = service
        .recall_for_session_start(Some("cc-book"), &["/repo".to_string()], 4, 5)
        .unwrap();

    assert_eq!(memories.len(), 2);
    assert_eq!(memories[0].title, "Project Decision");
    assert_eq!(memories[1].title, "Workspace Pattern");

    let rendered = service.format_recall_for_injection(&memories);
    assert!(rendered.contains("CC-Panes Auto Memory Recall"));
    assert!(rendered.contains("Use them silently"));
    assert!(rendered.contains("Project Decision"));
    assert!(!rendered.contains("Low Importance"));
}

#[test]
fn test_format_memories_markdown() {
    let memories = vec![Memory {
        id: "test-id".to_string(),
        title: "Test".to_string(),
        content: "Hello world".to_string(),
        scope: MemoryScope::Project,
        category: MemoryCategory::Fact,
        importance: 5,
        workspace_name: None,
        project_path: None,
        session_id: None,
        tags: vec!["rust".to_string()],
        source: "user".to_string(),
        created_at: "2025-01-01T00:00:00Z".to_string(),
        updated_at: "2025-01-01T00:00:00Z".to_string(),
        accessed_at: "2025-01-01T00:00:00Z".to_string(),
        access_count: 0,
        user_id: None,
        sync_status: "local_only".to_string(),
        sync_version: 0,
        is_deleted: false,
    }];

    let md = format_memories_markdown(&memories);
    assert!(md.contains("# Session Context"));
    assert!(md.contains("## Test [project/fact]"));
    assert!(md.contains("Hello world"));
    assert!(md.contains("Tags: rust"));
}
