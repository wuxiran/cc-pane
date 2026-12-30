use super::*;

#[derive(Deserialize, Serialize)]
struct Holder {
    notification: NotificationSettings,
}

fn parse(toml_src: &str) -> NotificationSettings {
    toml::from_str::<Holder>(toml_src)
        .expect("settings should parse")
        .notification
}

#[test]
fn legacy_four_field_config_gets_new_defaults() {
    let settings = parse(
        "[notification]\nenabled = true\nonExit = true\nonWaitingInput = true\nonlyWhenUnfocused = true\n",
    );
    assert!(settings.on_complete);
    assert_eq!(settings.delivery, NotificationDelivery::Popup);
    assert_eq!(settings.complete_action, NotificationCompleteAction::Card);
    assert!(!settings.popup_follow_desktop);
}

#[test]
fn legacy_config_with_waiting_input_off_keeps_completion_off() {
    let settings = parse(
        "[notification]\nenabled = true\nonExit = true\nonWaitingInput = false\nonlyWhenUnfocused = false\n",
    );
    assert!(!settings.on_waiting_input);
    assert!(!settings.on_complete);
    assert!(!settings.only_when_unfocused);
}

#[test]
fn empty_table_uses_defaults() {
    assert_eq!(parse("[notification]\n"), NotificationSettings::default());
}

#[test]
fn new_fields_roundtrip() {
    let original = NotificationSettings {
        on_complete: false,
        delivery: NotificationDelivery::Both,
        complete_action: NotificationCompleteAction::PopOutTerminal,
        popup_follow_desktop: true,
        ..NotificationSettings::default()
    };
    let text = toml::to_string(&Holder {
        notification: original.clone(),
    })
    .expect("serialize");
    assert!(text.contains("delivery = \"both\""));
    assert!(text.contains("completeAction = \"popOutTerminal\""));
    assert!(text.contains("popupFollowDesktop = true"));
    assert_eq!(parse(&text), original);
}

#[test]
fn unknown_enum_values_fall_back_to_defaults() {
    let settings =
        parse("[notification]\ndelivery = \"carrier-pigeon\"\ncompleteAction = \"dance\"\n");
    assert_eq!(settings.delivery, NotificationDelivery::Popup);
    assert_eq!(settings.complete_action, NotificationCompleteAction::Card);
}

#[test]
fn json_camel_case_matches_frontend_contract() {
    let value = serde_json::to_value(NotificationSettings::default()).expect("json");
    assert_eq!(value["onComplete"], true);
    assert_eq!(value["delivery"], "popup");
    assert_eq!(value["completeAction"], "card");
    assert_eq!(value["popupFollowDesktop"], false);
    assert_eq!(value["onlyWhenUnfocused"], true);
}

#[test]
fn delivery_channel_helpers() {
    assert!(NotificationDelivery::System.includes_system());
    assert!(!NotificationDelivery::System.includes_popup());
    assert!(!NotificationDelivery::Popup.includes_system());
    assert!(NotificationDelivery::Popup.includes_popup());
    assert!(NotificationDelivery::Both.includes_system());
    assert!(NotificationDelivery::Both.includes_popup());
}
