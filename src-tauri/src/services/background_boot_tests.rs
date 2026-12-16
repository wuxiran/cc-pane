use super::*;

#[test]
fn login_requires_explicit_auto_and_enabled_daemon() {
    let mut prefs = AppSettings::default();
    assert!(!requested(&prefs));
    prefs.orchestrator.background.login_startup = true;
    assert!(!requested(&prefs));
    prefs.orchestrator.host = "auto".into();
    assert_eq!(requested(&prefs), !prefs.orchestrator.desktop_is_host());
    prefs.terminal.daemon_enabled = false;
    assert!(!requested(&prefs));
}
