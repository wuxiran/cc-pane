use super::*;

#[test]
fn session_snooze_is_scoped_persistent_and_cancellable() {
    let root = tempfile::tempdir().unwrap();
    let service = NotificationPreferenceService::new(root.path().into());
    let until = now_ms() + 60_000;
    service.set_snooze("session-a", Some(until)).unwrap();
    let loaded = NotificationPreferenceService::new(root.path().into());
    assert!(loaded.snoozed(Some("session-a"), until - 1));
    assert!(!loaded.snoozed(Some("session-b"), until - 1));
    assert!(!loaded.snoozed(Some("session-a"), until));
    loaded.set_snooze("session-a", None).unwrap();
    assert!(!loaded.snoozed(Some("session-a"), now_ms()));
    assert!(root
        .path()
        .join("notification-preferences.json.bak")
        .exists());
}

#[test]
fn invalid_input_never_changes_preferences() {
    let root = tempfile::tempdir().unwrap();
    let service = NotificationPreferenceService::new(root.path().into());
    assert!(service
        .set_snooze("../session", Some(now_ms() + 1000))
        .is_err());
    assert!(service.set_snooze("session", Some(0)).is_err());
    assert!(service
        .set_snooze("session", Some(now_ms() + 8 * 86_400_000))
        .is_err());
    assert!(service.sound_path("../test.wav").is_err());
    assert!(!root.path().join("notification-preferences.json").exists());
}

#[test]
fn sound_policy_uses_layout_identity_and_default_removes_override() {
    let root = tempfile::tempdir().unwrap();
    let service = NotificationPreferenceService::new(root.path().into());
    service.set_sound("layout-1", LayoutSound::Silent).unwrap();
    assert!(matches!(
        service.get().layout_sounds["layout-1"],
        LayoutSound::Silent
    ));
    service.set_sound("layout-1", LayoutSound::Default).unwrap();
    assert!(service.get().layout_sounds.is_empty());
}

#[test]
fn global_pause_suppresses_every_session_until_cleared() {
    let root = tempfile::tempdir().unwrap();
    let service = NotificationPreferenceService::new(root.path().into());
    let now = now_ms();
    assert!(!service.snoozed(Some("session-a"), now));

    let prefs = service.set_global_pause(true).unwrap();
    assert_eq!(prefs.global_pause_until, Some(GLOBAL_PAUSE_INDEFINITE));
    assert!(service.snoozed(Some("session-a"), now));
    assert!(service.snoozed(None, now));
    // 持久化后新实例仍然暂停（勾选态跨重启保留）
    let loaded = NotificationPreferenceService::new(root.path().into());
    assert!(loaded.snoozed(Some("session-b"), now));

    let prefs = loaded.set_global_pause(false).unwrap();
    assert_eq!(prefs.global_pause_until, None);
    assert!(!loaded.snoozed(Some("session-a"), now));
}

#[test]
fn sound_muted_round_trips_and_defaults_off_for_legacy_files() {
    let root = tempfile::tempdir().unwrap();
    // 老数据文件没有新字段：serde default 兜底
    std::fs::write(
        root.path().join("notification-preferences.json"),
        r#"{"layoutSounds":{},"sessionSnoozes":{}}"#,
    )
    .unwrap();
    let service = NotificationPreferenceService::new(root.path().into());
    assert!(!service.sound_muted());
    assert_eq!(service.get().global_pause_until, None);

    let prefs = service.set_sound_muted(true).unwrap();
    assert!(prefs.sound_muted);
    let loaded = NotificationPreferenceService::new(root.path().into());
    assert!(loaded.sound_muted());
    // 静音不抑制系统通知判定（snoozed 只反映暂停/ Snooze）
    assert!(!loaded.snoozed(Some("session-a"), now_ms()));
}

#[test]
fn mute_until_expires_and_rejects_bad_deadlines() {
    let root = tempfile::tempdir().unwrap();
    let service = NotificationPreferenceService::new(root.path().into());
    let until = now_ms() + 30 * 60_000;
    service.mute_until(Some(until)).unwrap();
    assert!(service.snoozed(Some("session-a"), until - 1));
    assert!(!service.snoozed(Some("session-a"), until));

    assert!(service.mute_until(Some(0)).is_err());
    assert!(service.mute_until(Some(u64::MAX)).is_err());
    assert_eq!(service.get().global_pause_until, Some(until));

    service.mute_until(None).unwrap();
    assert!(!service.snoozed(None, now_ms()));
}
