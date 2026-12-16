use super::*;
use cc_panes_core::models::transfer::TransferSender;

fn record(id: &str, direction: TransferDirection) -> TransferRecord {
    TransferRecord {
        id: id.into(),
        direction,
        file_name: "IMG_0001.HEIC".into(),
        size: 2 * 1024 * 1024,
        mime_type: "image/heic".into(),
        path: "/Users/x/.cc-panes/uploads/IMG_0001.HEIC".into(),
        note: None,
        sender: TransferSender::Device,
        sender_label: Some("wu 的 iPhone".into()),
        target_device_id: None,
        source_device_id: Some("dev".into()),
        session_id: None,
        created_at: 0,
        expires_at: 1,
        source_mtime: None,
        delivered_to: vec![],
        pushed_at: None,
    }
}

#[test]
fn only_unseen_uploads_notify() {
    let records = vec![
        record("a", TransferDirection::ToComputer),
        record("b", TransferDirection::ToPhone),
        record("c", TransferDirection::ToComputer),
    ];
    let seen: HashSet<String> = ["a".to_string()].into_iter().collect();
    let fresh: Vec<&str> = new_uploads(&records, &seen)
        .iter()
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(fresh, vec!["c"]);
}

#[test]
fn signature_changes_on_ack_and_ignores_order() {
    let a = record("a", TransferDirection::ToPhone);
    let mut b = record("b", TransferDirection::ToPhone);
    let before = signature(&[a.clone(), b.clone()]);
    assert_eq!(before, signature(&[b.clone(), a.clone()]));
    b.delivered_to.push("dev".into());
    assert_ne!(before, signature(&[a, b]));
}

#[test]
fn upload_notification_names_sender_and_file() {
    let request = upload_notification(&record("a", TransferDirection::ToComputer));
    assert_eq!(request.title, "wu 的 iPhone 发来 IMG_0001.HEIC");
    assert_eq!(
        request.body.as_deref(),
        Some("2.0 MB · /Users/x/.cc-panes/uploads/IMG_0001.HEIC")
    );
    assert_eq!(request.dedupe_key.as_deref(), Some("transfer:a"));
    assert_eq!(request.only_when_unfocused, Some(false));
}
