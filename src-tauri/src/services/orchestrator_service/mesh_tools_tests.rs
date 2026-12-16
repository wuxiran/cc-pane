use super::ops::resolve_contact;
use crate::services::bot_mesh::{ContactGroup, ContactsView, SharedBot};

fn bot(id: &str, name: &str) -> SharedBot {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "avatar": "", "color": "", "engineId": "claude",
        "personaSummary": "", "status": "idle", "remotePolicy": "ask_origin", "chatId": format!("bot-{id}")
    }))
    .unwrap()
}

fn group(device_id: &str, name: &str, local: bool, bots: Vec<SharedBot>) -> ContactGroup {
    ContactGroup {
        device_id: device_id.into(),
        name: name.into(),
        local,
        status: "online".into(),
        online: true,
        error: None,
        address: None,
        instance_id: None,
        last_seen_at: None,
        bots,
    }
}

#[test]
fn resolves_by_device_and_bot_name() {
    let contacts = ContactsView {
        instance_id: None,
        device_name: "me".into(),
        groups: vec![
            group("local", "me", true, vec![bot("a", "Alice")]),
            group("dev-1", "Studio", false, vec![bot("b", "Bob")]),
        ],
    };
    assert_eq!(
        resolve_contact(&contacts, None, "alice").unwrap(),
        ("local".into(), "a".into())
    );
    assert_eq!(
        resolve_contact(&contacts, Some("studio"), "Bob").unwrap(),
        ("dev-1".into(), "b".into())
    );
    assert_eq!(
        resolve_contact(&contacts, Some("dev-1"), "b").unwrap(),
        ("dev-1".into(), "b".into())
    );
    assert!(resolve_contact(&contacts, Some("nowhere"), "b").is_err());
    assert!(resolve_contact(&contacts, None, "Bob").is_err());
}
