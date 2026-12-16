use super::*;
use serde_json::json;

#[test]
fn rejects_empty_profile_id() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let service = LayoutSnapshotService::new(db);
    let request = SaveLayoutSnapshotRequest {
        profile_id: " ".to_string(),
        workspace_id: None,
        workspace_name: None,
        payload: json!({}),
        saved_at: "2026-06-21T01:00:00Z".to_string(),
        source: "desktop".to_string(),
    };

    let error = service.save_snapshot(&request).expect_err("should reject");
    assert!(error.contains("profileId"));
}
