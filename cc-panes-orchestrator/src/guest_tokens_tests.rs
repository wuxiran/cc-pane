use super::*;

fn request(device: &str, launch: &str, label: &str) -> GuestGrantRequest {
    GuestGrantRequest {
        device_id: device.into(),
        launch_id: launch.into(),
        label: label.into(),
    }
}

#[test]
fn issued_token_is_prefixed_random_and_looks_up_its_grant() {
    let registry = GuestTokenRegistry::in_memory();
    let token = registry
        .issue(request("dev-1", "launch-1", "Win PC"))
        .unwrap();
    assert!(token.starts_with(GUEST_TOKEN_PREFIX));
    assert_eq!(
        token.len(),
        GUEST_TOKEN_PREFIX.len() + GUEST_TOKEN_RANDOM_BYTES * 2
    );
    let other = registry
        .issue(request("dev-1", "launch-2", "Win PC"))
        .unwrap();
    assert_ne!(token, other);

    let grant = registry.lookup(&token).unwrap();
    assert_eq!(grant.device_id, "dev-1");
    assert_eq!(grant.launch_id, "launch-1");
    assert_eq!(grant.label, "Win PC");
    assert_eq!(registry.lookup(&other).unwrap().launch_id, "launch-2");
}

#[test]
fn lookup_rejects_unknown_tampered_and_unprefixed_tokens() {
    let registry = GuestTokenRegistry::in_memory();
    let token = registry.issue(request("d", "l", "x")).unwrap();
    assert!(registry.lookup("").is_none());
    assert!(registry.lookup("abc123").is_none());
    assert!(registry
        .lookup(&token[GUEST_TOKEN_PREFIX.len()..])
        .is_none());
    let mut tampered = token.clone();
    tampered.pop();
    tampered.push(if token.ends_with('0') { '1' } else { '0' });
    assert!(registry.lookup(&tampered).is_none());
    assert!(registry
        .lookup(&format!("{GUEST_TOKEN_PREFIX}deadbeef"))
        .is_none());
}

#[test]
fn issue_validates_ids_and_defaults_label() {
    let registry = GuestTokenRegistry::in_memory();
    assert!(registry.issue(request(" ", "l", "x")).is_err());
    assert!(registry.issue(request("d", "", "x")).is_err());
    let token = registry.issue(request(" dev ", " l ", "  ")).unwrap();
    let grant = registry.lookup(&token).unwrap();
    assert_eq!(grant.device_id, "dev");
    assert_eq!(grant.launch_id, "l");
    assert_eq!(grant.label, "dev");
}

#[test]
fn reissuing_a_launch_replaces_its_previous_token() {
    let registry = GuestTokenRegistry::in_memory();
    let first = registry.issue(request("d", "l", "x")).unwrap();
    let second = registry.issue(request("d", "l", "x")).unwrap();
    assert!(registry.lookup(&first).is_none());
    assert!(registry.lookup(&second).is_some());
    assert_eq!(registry.list().len(), 1);
}

#[test]
fn revoke_launch_and_device_remove_only_matching_grants() {
    let registry = GuestTokenRegistry::in_memory();
    let a1 = registry.issue(request("dev-a", "l1", "A")).unwrap();
    let a2 = registry.issue(request("dev-a", "l2", "A")).unwrap();
    let b1 = registry.issue(request("dev-b", "l3", "B")).unwrap();

    assert_eq!(registry.revoke_launch("l1").unwrap(), 1);
    assert_eq!(registry.revoke_launch("l1").unwrap(), 0);
    assert!(registry.lookup(&a1).is_none());
    assert!(registry.lookup(&a2).is_some());

    assert_eq!(registry.revoke_device("dev-a").unwrap(), 1);
    assert!(registry.lookup(&a2).is_none());
    assert!(registry.lookup(&b1).is_some());
    assert_eq!(registry.revoke_device("nope").unwrap(), 0);
}

#[test]
fn grants_survive_reload_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let registry = GuestTokenRegistry::in_data_dir(dir.path());
    let kept = registry.issue(request("dev", "l1", "PC")).unwrap();
    let revoked = registry.issue(request("dev", "l2", "PC")).unwrap();
    registry.revoke_launch("l2").unwrap();

    let reloaded = GuestTokenRegistry::in_data_dir(dir.path());
    let grant = reloaded.lookup(&kept).unwrap();
    assert_eq!(grant.launch_id, "l1");
    assert_eq!(grant.label, "PC");
    assert!(!grant.created_at.is_empty());
    assert!(reloaded.lookup(&revoked).is_none());
}

#[test]
fn another_registry_instance_sees_new_grants_on_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let reader = GuestTokenRegistry::in_data_dir(dir.path());
    assert!(reader.list().is_empty());
    let writer = GuestTokenRegistry::in_data_dir(dir.path());
    let token = writer.issue(request("dev", "l1", "PC")).unwrap();
    assert_eq!(reader.lookup(&token).unwrap().launch_id, "l1");
}

#[test]
fn only_digests_are_written_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let registry = GuestTokenRegistry::in_data_dir(dir.path());
    let token = registry.issue(request("dev", "l1", "PC")).unwrap();
    let text = std::fs::read_to_string(dir.path().join(GUEST_TOKENS_FILE)).unwrap();
    assert!(!text.contains(&token));
    assert!(!text.contains(&token[GUEST_TOKEN_PREFIX.len()..]));
    assert!(text.contains(&sha256_hex(&token)));
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let record = &json["tokens"][0];
    assert_eq!(record["deviceId"], "dev");
    assert_eq!(record["launchId"], "l1");
    assert_eq!(record["label"], "PC");
    assert!(record["createdAt"].is_string());
    assert!(record["tokenSha256"].is_string());
}

#[cfg(unix)]
#[test]
fn token_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let registry = GuestTokenRegistry::in_data_dir(dir.path());
    registry.issue(request("dev", "l1", "PC")).unwrap();
    let mode = std::fs::metadata(dir.path().join(GUEST_TOKENS_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0);
}

#[test]
fn corrupt_file_rejects_everything() {
    let dir = tempfile::tempdir().unwrap();
    let registry = GuestTokenRegistry::in_data_dir(dir.path());
    let token = registry.issue(request("dev", "l1", "PC")).unwrap();
    std::fs::write(dir.path().join(GUEST_TOKENS_FILE), "{not json").unwrap();
    let fresh = GuestTokenRegistry::in_data_dir(dir.path());
    assert!(fresh.lookup(&token).is_none());
}
