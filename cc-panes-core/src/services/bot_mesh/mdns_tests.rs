use super::*;

// A dormant WebChild and an in-memory registration keep tests off the
// network. No service daemon, keyring or actual Web process is used.
fn listener() -> (WebAccessSettings, WebAccessStatus) {
    let web = WebAccessSettings {
        enabled: true,
        allow_devices: true,
        ..Default::default()
    };
    let mut status = crate::services::web_companion::WebChild::default().status(&web);
    status.running = true;
    status.pid = Some(42);
    (web, status)
}

#[test]
fn only_the_active_device_listener_is_eligible() {
    let (mut web, mut status) = listener();
    assert!(public_device_listener(&web, &status));
    web.allow_devices = false;
    web.allow_lan = true;
    assert!(!public_device_listener(&web, &status));
    web.allow_devices = true;
    web.enabled = false;
    assert!(!public_device_listener(&web, &status));
    web.enabled = true;
    status.enabled = false;
    assert!(!public_device_listener(&web, &status));
    status.enabled = true;
    status.running = false;
    assert!(!public_device_listener(&web, &status));
    status.running = true;
    status.pid = None;
    assert!(!public_device_listener(&web, &status));
    status.pid = Some(42);
    status.port = 1;
    assert!(!public_device_listener(&web, &status));
    status.port = web.port;
    status.bind_host = "127.0.0.1".into();
    assert!(!public_device_listener(&web, &status));
}

#[test]
fn disabled_discovery_does_not_touch_identity_or_announce_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let (web, mut status) = listener();
    let hub = MdnsHub::default();
    assert_eq!(hub.sync_background(dir.path(), false, &web, &status), None);
    assert!(dir.path().read_dir().unwrap().next().is_none());

    let legacy = serde_json::to_value(&status).unwrap();
    assert!(legacy.get("meshAdvertising").is_none());
    let old: WebAccessStatus = serde_json::from_value(legacy).unwrap();
    assert_eq!(old.mesh_advertising, None);
    status.running = false;
    status.mesh_advertising = hub.sync_background(dir.path(), true, &web, &status);
    assert_eq!(
        serde_json::to_value(&status).unwrap()["meshAdvertising"],
        false
    );
    assert!(dir.path().read_dir().unwrap().next().is_none());
}

#[test]
fn same_listener_keeps_registration_and_device_revocation_withdraws_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut web, status) = listener();
    let hub = MdnsHub::default();
    let ad = Advertisement {
        instance_id: "fixture".into(),
        name: "fixture".into(),
        version: "test".into(),
        port: status.port,
    };
    hub.lock().advertised = Some((
        ad,
        Registration::Mdns("fixture".into()),
        claim(dir.path()).unwrap(),
    ));
    assert_eq!(
        hub.sync_background(dir.path(), true, &web, &status),
        Some(true)
    );
    assert!(claim(dir.path()).is_none());
    web.allow_devices = false;
    assert_eq!(
        hub.sync_background(dir.path(), true, &web, &status),
        Some(false)
    );
    assert!(!hub.advertising());
    assert!(claim(dir.path()).is_some());
}

#[test]
fn one_advertiser_per_data_directory_until_release() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let old = claim(dir.path()).unwrap();
    assert!(claim(dir.path()).is_none());
    assert!(claim(other.path()).is_some());
    drop(old);
    assert!(claim(dir.path()).is_some());
}

#[test]
fn host_labels_are_dns_safe() {
    assert_eq!(host_label("Wu's Mac", "abc"), "Wu-s-Mac.local.");
    assert_eq!(
        host_label("吴的电脑", "abcdef123"),
        "ccpanes-abcdef12.local."
    );
}
