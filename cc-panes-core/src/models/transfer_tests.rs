use super::*;

fn record(direction: TransferDirection, target: Option<&str>) -> TransferRecord {
    TransferRecord {
        id: "t1".into(),
        direction,
        file_name: "a.pdf".into(),
        size: 10,
        mime_type: "application/pdf".into(),
        path: "/tmp/a.pdf".into(),
        note: None,
        sender: TransferSender::Desktop,
        sender_label: None,
        target_device_id: target.map(str::to_string),
        source_device_id: None,
        session_id: None,
        created_at: 0,
        expires_at: 1000,
        source_mtime: None,
        delivered_to: vec!["dev-a".into()],
        pushed_at: None,
    }
}

#[test]
fn visibility_follows_direction_target_and_expiry() {
    let all = record(TransferDirection::ToPhone, None);
    assert!(all.visible_to_device("dev-x", 10));
    assert!(!all.visible_to_device("dev-x", 1000), "expired");
    let targeted = record(TransferDirection::ToPhone, Some("dev-a"));
    assert!(targeted.visible_to_device("dev-a", 10));
    assert!(!targeted.visible_to_device("dev-b", 10));
    assert!(!record(TransferDirection::ToComputer, None).visible_to_device("dev-a", 10));
}

#[test]
fn view_computes_delivered_per_caller_and_serializes_camel_case() {
    let r = record(TransferDirection::ToPhone, None);
    assert!(r.view(Some("dev-a")).delivered);
    assert!(!r.view(Some("dev-b")).delivered);
    assert!(r.view(None).delivered);
    let json = serde_json::to_value(r.view(Some("dev-b"))).unwrap();
    assert_eq!(json["direction"], "toPhone");
    assert_eq!(json["fileName"], "a.pdf");
    assert_eq!(json["mimeType"], "application/pdf");
    assert_eq!(json["sender"], "desktop");
    assert_eq!(json["targetDeviceId"], serde_json::Value::Null);
    assert_eq!(json["delivered"], false);
    assert!(json.get("note").is_none());
}

#[test]
fn human_size_scales_units() {
    assert_eq!(human_size(12), "12 B");
    assert_eq!(human_size(2048), "2.0 KB");
    assert_eq!(human_size(5 * 1024 * 1024 + 300 * 1024), "5.3 MB");
    assert_eq!(human_size(200 * 1024 * 1024), "200 MB");
}

#[test]
fn sender_parse_defaults_to_desktop() {
    assert_eq!(TransferSender::parse(Some("agent")), TransferSender::Agent);
    assert_eq!(TransferSender::parse(Some("cli")), TransferSender::Cli);
    assert_eq!(
        TransferSender::parse(Some("weird")),
        TransferSender::Desktop
    );
    assert_eq!(TransferSender::parse(None), TransferSender::Desktop);
}
