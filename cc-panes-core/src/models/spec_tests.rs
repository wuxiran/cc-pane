use super::*;

#[test]
fn test_spec_status_round_trip() {
    let statuses = vec![SpecStatus::Draft, SpecStatus::Active, SpecStatus::Archived];
    for status in statuses {
        let s = status.as_str();
        let parsed: SpecStatus = s.parse().unwrap();
        assert_eq!(parsed, status);
    }
}

#[test]
fn test_spec_status_serde() {
    let json = r#""active""#;
    let status: SpecStatus = serde_json::from_str(json).unwrap();
    assert_eq!(status, SpecStatus::Active);

    let serialized = serde_json::to_string(&status).unwrap();
    assert_eq!(serialized, r#""active""#);
}

#[test]
fn test_spec_entry_json_camel_case() {
    let entry = SpecEntry {
        id: "test-id".to_string(),
        project_path: "/path/to/project".to_string(),
        title: "Add dark mode".to_string(),
        file_name: "add-dark-mode.spec.md".to_string(),
        status: SpecStatus::Draft,
        todo_id: None,
        created_at: "2026-03-15T00:00:00Z".to_string(),
        updated_at: "2026-03-15T00:00:00Z".to_string(),
        archived_at: None,
    };
    let json = serde_json::to_string(&entry).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(value.get("projectPath").is_some());
    assert!(value.get("fileName").is_some());
    assert!(value.get("createdAt").is_some());
    assert!(value.get("project_path").is_none());
}
