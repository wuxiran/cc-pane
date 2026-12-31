use super::*;

fn registration(device_id: &str, token: &str) -> PushRegistration {
    PushRegistration {
        device_id: device_id.into(),
        device_token: token.into(),
        platform: "ios".into(),
        environment: ApnsEnvironment::Sandbox,
        bundle_id: "com.example.app".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        watch: None,
        capabilities: Vec::new(),
    }
}

#[test]
fn chat_capability_defaults_to_old_app_and_follows_reregistration() {
    let dir = std::env::temp_dir().join(format!("ccp-push-caps-{}", rand::random::<u64>()));
    let store = PushStore::in_dir(&dir);
    let token = "d".repeat(64);
    // 旧版 App：没声明
    store.upsert(registration("dev1", &token)).unwrap();
    assert!(!PushStore::in_dir(&dir).list()[0].supports_chat());
    // 升级后重新登记
    store
        .upsert(PushRegistration {
            capabilities: vec![CAPABILITY_CHAT.into()],
            ..registration("dev1", &token)
        })
        .unwrap();
    assert!(PushStore::in_dir(&dir).list()[0].supports_chat());
    // 降级回旧版：不沿用
    store.upsert(registration("dev1", &token)).unwrap();
    assert!(!store.list()[0].supports_chat());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn watch_is_saved_and_survives_reregistration() {
    let dir = std::env::temp_dir().join(format!("ccp-push-watch-{}", rand::random::<u64>()));
    let store = PushStore::in_dir(&dir);
    let token = "c".repeat(64);
    assert_eq!(store.set_watch("dev1", PushWatch::default()).unwrap(), 0);
    store.upsert(registration("dev1", &token)).unwrap();
    let watch = PushWatch {
        session_ids: vec!["s1".into()],
        ..PushWatch::default()
    };
    assert_eq!(store.set_watch("dev1", watch.clone()).unwrap(), 1);
    // App 重新登记（不带 watch）：保留
    store.upsert(registration("dev1", &token)).unwrap();
    assert_eq!(store.list()[0].watch.as_ref(), Some(&watch));
    assert_eq!(
        PushStore::in_dir(&dir).list()[0].watch.as_ref(),
        Some(&watch)
    );
    // 旧文件（没有 watch 字段）照常读
    let legacy: PushRegistration = serde_json::from_value(serde_json::json!({
        "deviceId": "d", "deviceToken": token, "platform": "ios", "environment": "sandbox",
        "bundleId": "com.example.app", "updatedAt": "x"
    }))
    .unwrap();
    assert!(legacy.watch.is_none());
    assert!(!legacy.supports_chat());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn upsert_dedupes_and_persists() {
    let dir = std::env::temp_dir().join(format!("ccp-push-store-{}", rand::random::<u64>()));
    let store = PushStore::in_dir(&dir);
    let token_a = "a".repeat(64);
    let token_b = "b".repeat(64);
    store.upsert(registration("dev1", &token_a)).unwrap();
    // 同一设备换了 APNs 令牌（重装）：替换
    store.upsert(registration("dev1", &token_b)).unwrap();
    assert_eq!(store.list().len(), 1);
    // 同一 APNs 令牌换了设备 id（重新配对）：替换
    store.upsert(registration("dev2", &token_b)).unwrap();
    assert_eq!(store.list().len(), 1);
    assert_eq!(store.list()[0].device_id, "dev2");

    let reloaded = PushStore::in_dir(&dir);
    assert_eq!(reloaded.list(), store.list());

    assert_eq!(store.remove_device("dev1", None).unwrap(), 0);
    assert_eq!(store.remove_device("dev2", Some(&token_a)).unwrap(), 0);
    assert_eq!(store.remove_device("dev2", Some(&token_b)).unwrap(), 1);
    assert!(store.list().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn validates_tokens_and_bundle_ids() {
    assert!(valid_device_token(&"0f".repeat(32)));
    assert!(!valid_device_token("xyz"));
    assert!(!valid_device_token(&"g".repeat(64)));
    assert!(valid_bundle_id("com.wuxiran.ccpanes"));
    assert!(!valid_bundle_id("com/evil"));
    assert!(!valid_bundle_id(""));
}
