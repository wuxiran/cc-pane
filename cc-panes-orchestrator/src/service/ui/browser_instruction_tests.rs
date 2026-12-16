use super::browser_instruction_line;
use cc_panes_core::models::settings::AgentBrowser;

#[test]
fn builtin_without_ego_keeps_original_line() {
    let line = browser_instruction_line(AgentBrowser::Builtin, false);
    assert!(line.starts_with("浏览器: open_browser_tab"));
    assert!(!line.contains("ego"));
}

#[test]
fn builtin_with_ego_installed_settles_preference() {
    let line = browser_instruction_line(AgentBrowser::Builtin, true);
    assert!(
        line.contains("open_browser_tab") && line.contains("ego-browser skill 只在用户点名时用")
    );
}

#[test]
fn ego_mode_points_to_skill_or_install() {
    assert!(browser_instruction_line(AgentBrowser::Ego, true).contains("`ego-browser skill`"));
    assert!(browser_instruction_line(AgentBrowser::Ego, false).contains("lite.ego.app"));
}

#[test]
fn agent_browser_setting_defaults_and_roundtrips() {
    let general: cc_panes_core::models::settings::GeneralSettings =
        serde_json::from_value(serde_json::json!({"autoStart": false, "language": "zh-CN"}))
            .unwrap();
    assert_eq!(general.agent_browser, AgentBrowser::Builtin);
    assert_eq!(
        serde_json::to_value(AgentBrowser::Ego).unwrap(),
        serde_json::json!("ego")
    );
}
