use super::*;

fn temp_service(name: &str) -> (TransferService, PathBuf) {
    let root = std::env::temp_dir().join(format!("ccp-transfer-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    (TransferService::in_data_dir(&root), root)
}

#[test]
fn create_to_phone_records_file_metadata() {
    let (service, root) = temp_service("create");
    let file = root.join("report v2.pdf");
    std::fs::write(&file, b"hello").unwrap();
    let record = service
        .create_to_phone(CreateToPhone {
            path: file.to_string_lossy().to_string(),
            device_id: Some("  dev-1 ".into()),
            note: Some("  看下这个  ".into()),
            sender: Some("agent".into()),
            sender_label: Some("Claude Code · cc-pane".into()),
        })
        .unwrap();
    assert_eq!(record.file_name, "report v2.pdf");
    assert_eq!(record.size, 5);
    assert_eq!(record.mime_type, "application/pdf");
    assert_eq!(record.direction, TransferDirection::ToPhone);
    assert_eq!(record.sender, TransferSender::Agent);
    assert_eq!(record.target_device_id.as_deref(), Some("dev-1"));
    assert_eq!(record.note.as_deref(), Some("看下这个"));
    assert_eq!(record.expires_at - record.created_at, TRANSFER_TTL_MS);
    assert!(record.source_mtime.is_some());
    assert_eq!(service.get(&record.id), Some(record.clone()));
    assert_eq!(service.list(), vec![record]);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn create_to_phone_rejects_missing_dirs_and_relative() {
    let (service, root) = temp_service("reject");
    let missing = root.join("nope.txt").to_string_lossy().to_string();
    assert!(matches!(
        service.create_to_phone(CreateToPhone {
            path: missing,
            ..Default::default()
        }),
        Err(TransferError::NotFound(_))
    ));
    assert!(matches!(
        service.create_to_phone(CreateToPhone {
            path: root.to_string_lossy().to_string(),
            ..Default::default()
        }),
        Err(TransferError::NotAFile(_))
    ));
    assert!(matches!(
        service.create_to_phone(CreateToPhone {
            path: "rel/a.txt".into(),
            ..Default::default()
        }),
        Err(TransferError::Invalid(_))
    ));
    assert!(matches!(
        service.create_to_phone(CreateToPhone {
            path: "  ".into(),
            ..Default::default()
        }),
        Err(TransferError::Invalid(_))
    ));
    assert!(service.list().is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ack_is_idempotent_and_delete_and_expiry_only_drop_records() {
    let (service, root) = temp_service("ack");
    let file = root.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let record = service
        .create_to_phone(CreateToPhone {
            path: file.to_string_lossy().to_string(),
            ..Default::default()
        })
        .unwrap();
    service.ack(&record.id, "dev-a").unwrap();
    let acked = service.ack(&record.id, "dev-a").unwrap().unwrap();
    assert_eq!(acked.delivered_to, vec!["dev-a".to_string()]);
    assert!(service.ack("0000", "dev-a").unwrap().is_none());

    service.mark_pushed(&record.id, 42).unwrap();
    assert_eq!(service.get(&record.id).unwrap().pushed_at, Some(42));

    assert_eq!(service.cleanup_expired(record.created_at + 1), 0);
    assert_eq!(service.cleanup_expired(record.expires_at), 1);
    assert!(service.get(&record.id).is_none());
    assert!(file.exists(), "source file is never touched");
    assert!(!service.delete(&record.id).unwrap());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn ids_with_path_characters_are_rejected() {
    let (service, root) = temp_service("ids");
    assert!(is_valid_transfer_id("6f1c2d3e-aaaa-bbbb-cccc-000000000000"));
    for bad in ["", "../x", "a/b", "abc.json", "zz"] {
        assert!(!is_valid_transfer_id(bad), "{bad}");
        assert!(service.get(bad).is_none());
        assert!(!service.delete(bad).unwrap());
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn list_sorts_newest_first_and_skips_corrupt_files() {
    let (service, root) = temp_service("list");
    let file = root.join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let mut first = service
        .create_to_phone(CreateToPhone {
            path: file.to_string_lossy().to_string(),
            ..Default::default()
        })
        .unwrap();
    first.created_at -= 1000;
    service.insert(&first).unwrap();
    let second = service
        .create_to_phone(CreateToPhone {
            path: file.to_string_lossy().to_string(),
            ..Default::default()
        })
        .unwrap();
    std::fs::write(service.records_dir().join("broken.json"), b"{not json").unwrap();
    let ids: Vec<String> = service.list().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec![second.id, first.id]);
    let _ = std::fs::remove_dir_all(root);
}
