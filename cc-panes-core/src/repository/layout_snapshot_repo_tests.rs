use super::*;
use serde_json::json;

fn request(profile_id: &str, saved_at: &str, title: &str) -> SaveLayoutSnapshotRequest {
    SaveLayoutSnapshotRequest {
        profile_id: profile_id.to_string(),
        workspace_id: Some("workspace-1".to_string()),
        workspace_name: Some("Workspace One".to_string()),
        payload: json!({
            "layouts": [{
                "id": "layout-1",
                "name": "main",
                "rootPane": {
                    "type": "panel",
                    "id": "panel-1",
                    "tabs": [{
                        "id": "tab-1",
                        "title": title,
                        "contentType": "terminal",
                        "sessionId": "session-1"
                    }],
                    "activeTabId": "tab-1"
                },
                "activePaneId": "panel-1"
            }],
            "currentLayoutId": "layout-1"
        }),
        saved_at: saved_at.to_string(),
        source: "desktop".to_string(),
    }
}

#[test]
fn save_and_load_snapshot_round_trips_opaque_payload() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let repo = LayoutSnapshotRepository::new(db);

    repo.save_snapshot(&request("default", "2026-06-21T01:00:00Z", "Codex"))
        .expect("save");

    let loaded = repo
        .load_snapshot("default")
        .expect("load")
        .expect("snapshot");
    assert_eq!(loaded.profile_id, "default");
    assert_eq!(loaded.workspace_id.as_deref(), Some("workspace-1"));
    assert_eq!(
        loaded.payload["layouts"][0]["rootPane"]["tabs"][0]["sessionId"],
        "session-1"
    );
}

#[test]
fn save_replaces_existing_profile_snapshot() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let repo = LayoutSnapshotRepository::new(db);

    repo.save_snapshot(&request("default", "2026-06-21T01:00:00Z", "Old"))
        .expect("first save");
    repo.save_snapshot(&request("default", "2026-06-21T01:01:00Z", "New"))
        .expect("second save");

    let loaded = repo
        .load_snapshot("default")
        .expect("load")
        .expect("snapshot");
    assert_eq!(loaded.saved_at, "2026-06-21T01:01:00Z");
    assert_eq!(
        loaded.payload["layouts"][0]["rootPane"]["tabs"][0]["title"],
        "New"
    );
}

#[test]
fn clear_snapshot_removes_only_matching_profile() {
    let db = Arc::new(Database::new_in_memory().expect("db"));
    let repo = LayoutSnapshotRepository::new(db);

    repo.save_snapshot(&request("default", "2026-06-21T01:00:00Z", "Default"))
        .expect("save default");
    repo.save_snapshot(&request("other", "2026-06-21T01:00:00Z", "Other"))
        .expect("save other");

    repo.clear_snapshot("default").expect("clear");

    assert!(repo
        .load_snapshot("default")
        .expect("load default")
        .is_none());
    assert!(repo.load_snapshot("other").expect("load other").is_some());
}
