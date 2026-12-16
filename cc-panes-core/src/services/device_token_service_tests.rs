use super::*;

fn temp_service(name: &str) -> DeviceTokenService {
    let dir = std::env::temp_dir().join(format!(
        "cc-panes-device-token-{name}-{}",
        uuid::Uuid::new_v4()
    ));
    DeviceTokenService::in_data_dir(&dir)
}

#[test]
fn mesh_challenge_is_answered_only_for_issued_tokens() {
    let service = temp_service("mesh-proof");
    let (_record, token) = service.create("peer").unwrap();
    let nonce = "n".repeat(super::super::mesh_proof::NONCE_MIN);
    let (key_id, expected) = super::super::mesh_proof::expected_proof(&token, &nonce);
    let answer = service.answer_mesh_challenge(&key_id, &nonce).unwrap();
    assert!(super::super::mesh_proof::proof_matches(&expected, &answer));
    let (other, _) = super::super::mesh_proof::expected_proof("ccp_dev_never", &nonce);
    assert!(service.answer_mesh_challenge(&other, &nonce).is_none());
    assert!(service
        .answer_mesh_challenge(&key_id, "bad nonce")
        .is_none());
}

#[test]
fn create_verify_revoke_roundtrip() {
    let service = temp_service("roundtrip");
    assert!(!service.has_tokens());
    let (record, token) = service.create("laptop").expect("create");
    assert!(token.starts_with(DEVICE_TOKEN_PREFIX));
    assert_ne!(record.token_sha256, token, "plaintext must not be stored");
    assert_eq!(
        service.verify(&token).map(|r| r.id),
        Some(record.id.clone())
    );
    assert!(service.verify("ccp_dev_nope").is_none());
    assert!(service.verify(&record.token_sha256).is_none());

    assert_eq!(service.revoke(&record.id).expect("revoke"), 1);
    assert!(service.verify(&token).is_none());
}

#[test]
fn independent_device_writers_serialize_redemption_and_revoke() {
    let root = tempfile::tempdir().unwrap();
    let desktop = DeviceTokenService::in_data_dir(root.path());
    let (old, _) = desktop.create("retiring").unwrap();
    let (code, _) = desktop.create_pairing_code().unwrap();
    let barrier = std::sync::Barrier::new(3);
    let redeem = || {
        let web = DeviceTokenService::in_data_dir(root.path());
        barrier.wait();
        matches!(
            web.redeem_pairing_code(&code, "fixture").unwrap(),
            PairingOutcome::Paired { .. }
        )
    };
    std::thread::scope(|scope| {
        let a = scope.spawn(redeem);
        let b = scope.spawn(redeem);
        barrier.wait();
        assert_eq!(desktop.revoke(&old.id).unwrap(), 1);
        assert_ne!(a.join().unwrap(), b.join().unwrap());
    });
    let records = DeviceTokenService::in_data_dir(root.path()).list();
    assert_eq!(records.len(), 1);
    assert!(records[0].paired && records[0].id != old.id);
}

#[test]
fn only_pairing_redemption_can_issue_an_approval_identity() {
    let root = tempfile::tempdir().unwrap();
    let service = DeviceTokenService::in_data_dir(root.path());
    let (manual, bearer) = service.create_with_ttl("test", Some(90)).unwrap();
    assert!(service.verify(&bearer).is_some());
    assert!(service.current_workflow_approver(&manual.id).is_none());
    let (code, _) = service.create_pairing_code_with_ttl(None).unwrap();
    let PairingOutcome::Paired { record, token } =
        service.redeem_pairing_code(&code, "fixture").unwrap()
    else {
        panic!("test pairing rejected");
    };
    assert!(service.current_workflow_approver(&record.id).is_some());
    let mut raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(service.path()).unwrap()).unwrap();
    for item in raw["tokens"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("paired");
    }
    std::fs::write(service.path(), serde_json::to_vec(&raw).unwrap()).unwrap();
    let reopened = DeviceTokenService::in_data_dir(root.path());
    assert!(reopened.verify(&token).is_some());
    assert!(reopened.current_workflow_approver(&record.id).is_none());
}

#[test]
fn workflow_approver_does_not_reuse_cached_identity_after_replacement() {
    let root = tempfile::tempdir().unwrap();
    let service = DeviceTokenService::in_data_dir(root.path());
    let (code, _) = service.create_pairing_code().unwrap();
    let PairingOutcome::Paired { record: old, .. } =
        service.redeem_pairing_code(&code, "fixture").unwrap()
    else {
        panic!("test pairing rejected");
    };
    let previous = std::fs::metadata(service.path())
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(service.list(), [old.clone()]);
    assert_eq!(
        service.current_workflow_approver(&old.id),
        Some(old.clone())
    );
    let changed = std::fs::read_to_string(service.path())
        .unwrap()
        .replace(&old.id, &uuid::Uuid::new_v4().to_string());
    std::fs::write(service.path(), changed).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(service.path())
        .unwrap()
        .set_modified(previous)
        .unwrap();
    assert!(service.current_workflow_approver(&old.id).is_none());
}

#[test]
fn external_writer_is_picked_up() {
    let service = temp_service("external");
    let other = DeviceTokenService::new(service.path().to_path_buf());
    assert!(service.list().is_empty());
    let (_, token) = other.create("desk").expect("create");
    assert!(service.verify(&token).is_some());
    other.revoke("desk").expect("revoke by name");
    assert!(service.verify(&token).is_none());
}

#[test]
fn pairing_code_is_single_use_and_limited_in_attempts() {
    let service = temp_service("pairing");
    assert!(matches!(
        service.redeem_pairing_code("123456", "x").expect("redeem"),
        PairingOutcome::Rejected(PairingRejection::Expired)
    ));

    let (code, _) = service.create_pairing_code().expect("code");
    assert_eq!(code.len(), 6);
    assert!(service.pairing_active());
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert!(matches!(
        service.redeem_pairing_code(wrong, "x").expect("redeem"),
        PairingOutcome::Rejected(PairingRejection::Invalid)
    ));
    let PairingOutcome::Paired { record, token } = service
        .redeem_pairing_code(&code, "laptop")
        .expect("redeem")
    else {
        panic!("correct code must pair");
    };
    assert_eq!(record.name, "laptop");
    assert!(service.verify(&token).is_some());
    // 用过即作废
    assert!(!service.pairing_active());
    assert!(matches!(
        service.redeem_pairing_code(&code, "again").expect("redeem"),
        PairingOutcome::Rejected(PairingRejection::Expired)
    ));

    // 错 5 次作废，正确码也不再可用
    let (code, _) = service.create_pairing_code().expect("code");
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for attempt in 1..=PAIRING_MAX_ATTEMPTS {
        let outcome = service.redeem_pairing_code(wrong, "x").expect("redeem");
        let expected = if attempt == PAIRING_MAX_ATTEMPTS {
            PairingRejection::TooManyAttempts
        } else {
            PairingRejection::Invalid
        };
        assert!(matches!(outcome, PairingOutcome::Rejected(reason) if reason == expected));
    }
    assert!(!service.pairing_active());
    assert!(matches!(
        service.redeem_pairing_code(&code, "x").expect("redeem"),
        PairingOutcome::Rejected(PairingRejection::Expired)
    ));
    // 令牌没有被配对码逻辑冲掉
    assert!(service.verify(&token).is_some());
}

#[test]
fn instance_id_is_generated_once_and_stable() {
    let service = temp_service("instance-id");
    let first = service.instance_id().expect("id");
    assert!(!first.is_empty());
    assert_eq!(service.instance_id().as_deref(), Some(first.as_str()));
    let again = DeviceTokenService::new(service.path().to_path_buf());
    assert_eq!(again.instance_id(), Some(first));
}

#[test]
fn expired_tokens_are_rejected_and_listed_as_expired() {
    let service = temp_service("expiry");
    let (forever, forever_token) = service.create("old").expect("create");
    assert!(
        forever.expires_at.is_none(),
        "legacy/CLI tokens never expire"
    );
    let (_, fresh_token) = service.create_with_ttl("fresh", Some(30)).expect("create");
    let (stale, stale_token) = service.create_with_ttl("stale", Some(30)).expect("create");

    // 把 stale 的过期时间改到过去（模拟 30 天后）
    let mut file = service.read_file().expect("read");
    for record in &mut file.tokens {
        if record.id == stale.id {
            record.expires_at =
                Some((chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339());
        }
    }
    service.write_file(&file).expect("write");

    assert!(service.verify(&forever_token).is_some());
    assert!(service.verify(&fresh_token).is_some());
    assert!(
        service.verify(&stale_token).is_none(),
        "expired token must be rejected"
    );
    assert!(service
        .verify_and_touch(&stale_token, Some("10.0.0.1"))
        .is_none());

    let entries = service.list_entries();
    let stale_entry = entries
        .iter()
        .find(|entry| entry.id == stale.id)
        .expect("listed");
    assert!(stale_entry.expired);
    assert!(entries
        .iter()
        .filter(|entry| entry.id != stale.id)
        .all(|entry| !entry.expired));
    // 已过期的令牌仍可移除
    assert_eq!(service.revoke(&stale.id).expect("revoke"), 1);
}

#[test]
fn legacy_records_without_expiry_deserialize_as_never_expiring() {
    let service = temp_service("legacy");
    std::fs::create_dir_all(service.path().parent().unwrap()).unwrap();
    std::fs::write(
        service.path(),
        r#"{"tokens":[{"id":"a","name":"n","hint":"h","tokenSha256":"x","createdAt":"2024-01-01T00:00:00Z"}]}"#,
    )
    .unwrap();
    let entries = service.list_entries();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].expires_at.is_none());
    assert!(!entries[0].expired);
}

#[test]
fn pairing_ttl_is_applied_to_redeemed_token() {
    let service = temp_service("pairing-ttl");
    let (code, _) = service.create_pairing_code().expect("code");
    let PairingOutcome::Paired { record, .. } = service
        .redeem_pairing_code(&code, "laptop")
        .expect("redeem")
    else {
        panic!("pair");
    };
    let expires = chrono::DateTime::parse_from_rfc3339(record.expires_at.as_deref().unwrap())
        .unwrap()
        .with_timezone(&chrono::Utc);
    let days = (expires - chrono::Utc::now()).num_days();
    assert!(
        (89..=90).contains(&days),
        "default ttl is 90 days, got {days}"
    );

    let (code, _) = service.create_pairing_code_with_ttl(None).expect("code");
    let PairingOutcome::Paired { record, .. } =
        service.redeem_pairing_code(&code, "desk").expect("redeem")
    else {
        panic!("pair");
    };
    assert!(record.expires_at.is_none(), "never = no expiry");
}

#[test]
fn activity_is_recorded_and_throttled_without_touching_token_file() {
    let service = temp_service("activity");
    let (record, token) = service.create("laptop").expect("create");
    let tokens_before = std::fs::read_to_string(service.path()).expect("tokens");

    assert!(service
        .verify_and_touch(&token, Some("192.168.1.5"))
        .is_some());
    let entry = service.list_entries().remove(0);
    assert_eq!(entry.last_ip.as_deref(), Some("192.168.1.5"));
    let first_seen = entry.last_seen_at.clone().expect("seen");

    // 一分钟内的第二次鉴权不落盘
    assert!(!service
        .touch(&record.id, Some("192.168.1.9"))
        .expect("touch"));
    let entry = service.list_entries().remove(0);
    assert_eq!(entry.last_ip.as_deref(), Some("192.168.1.5"));
    assert_eq!(entry.last_seen_at.as_deref(), Some(first_seen.as_str()));

    // 节流窗口过去后再写
    service
        .activity_writes
        .lock()
        .unwrap()
        .insert(record.id.clone(), Instant::now() - ACTIVITY_WRITE_INTERVAL);
    assert!(service
        .touch(&record.id, Some("192.168.1.9"))
        .expect("touch"));
    assert_eq!(
        service.list_entries().remove(0).last_ip.as_deref(),
        Some("192.168.1.9")
    );

    // 令牌文件从未被活跃度改写：另一进程的吊销不会被覆盖
    assert_eq!(
        std::fs::read_to_string(service.path()).expect("tokens"),
        tokens_before
    );
    let other = DeviceTokenService::new(service.path().to_path_buf());
    other.revoke(&record.id).expect("revoke");
    assert!(service
        .verify_and_touch(&token, Some("192.168.1.9"))
        .is_none());
}

#[test]
fn revoke_all_except_keeps_the_caller() {
    let service = temp_service("revoke-others");
    let (keep, keep_token) = service.create("me").expect("create");
    let (_, other_a) = service.create("a").expect("create");
    let (_, other_b) = service.create_with_ttl("b", Some(30)).expect("create");
    assert_eq!(
        service.revoke_all_except(Some(&keep.id)).expect("revoke"),
        2
    );
    assert!(service.verify(&keep_token).is_some());
    assert!(service.verify(&other_a).is_none());
    assert!(service.verify(&other_b).is_none());
    assert_eq!(service.revoke_all_except(None).expect("revoke"), 1);
    assert!(service.list().is_empty());
}

#[test]
fn corrupt_file_rejects_everything() {
    let service = temp_service("corrupt");
    let (_, token) = service.create("desk").expect("create");
    assert!(service.verify(&token).is_some());
    std::fs::write(service.path(), "{not json").expect("corrupt");
    assert!(service.verify(&token).is_none());
}
