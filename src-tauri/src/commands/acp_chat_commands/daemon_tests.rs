use super::*;

#[test]
fn acp_routing_keeps_the_startup_host_mode_until_restart() {
    if std::env::var_os("CC_PANES_ORCHESTRATOR_HOST").is_some() {
        return; // The env override pins both sides; nothing to compare.
    }
    let dir = tempfile::tempdir().unwrap();
    let settings = cc_panes_core::services::SettingsService::new_with_config_path(
        dir.path().join("config.toml"),
    );
    let auto = serde_json::from_str(r#"{"host":"auto"}"#).unwrap();
    settings
        .update_desktop_settings(settings.get_settings(), auto, |_, _| Ok(()))
        .unwrap();
    let mode = StartupHostMode::capture(&settings.get_settings().orchestrator);
    assert!(!desktop_is_host_for_routing(Some(mode)));
    // The user switches back to desktop; the UI says a restart is required.
    let desktop = serde_json::from_str(r#"{"host":"desktop"}"#).unwrap();
    settings
        .update_desktop_settings(settings.get_settings(), desktop, |_, _| Ok(()))
        .unwrap();
    assert!(settings.get_settings().orchestrator.desktop_is_host());
    // Chats the daemon owns must stay routed to it until restart.
    assert!(!desktop_is_host_for_routing(Some(mode)));
    assert!(desktop_is_host_for_routing(None));
    // Every routing decision in this module must use the captured mode.
    let source = include_str!("daemon.rs");
    let body = &source[..source.find("#[cfg(test)]").unwrap()];
    assert!(!body.contains(".get_settings()"));
}
#[test]
fn acp_remote_replay_filters_duplicates_and_handles_a_reset() {
    let mut seq = 4;
    let event = json!({"type":"event","seq":5,"kind":"update","payload":{"newKind":true}});
    assert_eq!(
        project("tab", &mut seq, &event).unwrap(),
        json!({"chatId":"tab","kind":"update","payload":{"newKind":true}})
    );
    assert!(project("tab", &mut seq, &event).is_none());
    assert!(project(
        "tab",
        &mut seq,
        &json!({"type":"reset","floorSeq":2,"snapshot":{"phase":"ready"}})
    )
    .is_some());
    assert_eq!(seq, 1);
    assert!(project("tab", &mut seq, &event).is_some());
}
