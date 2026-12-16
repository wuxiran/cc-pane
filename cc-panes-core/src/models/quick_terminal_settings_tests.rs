use super::*;

#[test]
fn missing_fields_fall_back_to_defaults() {
    // 老配置文件不含这些键，反序列化必须整体回落默认而不是失败
    let parsed: QuickTerminalSettings = serde_json::from_str("{}").unwrap();
    assert!(parsed.enabled);
    assert!(parsed.auto_hide_on_blur);
    assert_eq!(parsed.height_fraction, default_height_fraction());
    assert_eq!(parsed.shortcut, default_shortcut());
}

#[test]
fn defaults_follow_debug_assertions_for_shortcut() {
    let expected = if cfg!(debug_assertions) {
        "Ctrl+Alt+Shift+Q"
    } else {
        "Ctrl+Alt+Q"
    };
    assert_eq!(QuickTerminalSettings::default().shortcut, expected);
}

#[test]
fn height_fraction_is_clamped_or_repaired() {
    for (input, expected) in [
        (5.0, MAX_HEIGHT_FRACTION),
        (0.01, MIN_HEIGHT_FRACTION),
        // 非有限值回落默认
        (f64::NAN, default_height_fraction()),
    ] {
        let mut s = QuickTerminalSettings {
            height_fraction: input,
            ..Default::default()
        };
        s.merge_missing_defaults();
        assert_eq!(s.height_fraction, expected, "input: {input}");
    }
}

#[test]
fn empty_shortcut_is_repaired() {
    let mut s = QuickTerminalSettings {
        shortcut: "   ".to_string(),
        ..Default::default()
    };
    s.merge_missing_defaults();
    assert_eq!(s.shortcut, default_shortcut());
}

#[test]
fn round_trips_with_camel_case_keys() {
    let parsed: QuickTerminalSettings =
        serde_json::from_str(r#"{"autoHideOnBlur":false,"heightFraction":0.6}"#).unwrap();
    assert!(!parsed.auto_hide_on_blur);
    assert_eq!(parsed.height_fraction, 0.6);

    let json = serde_json::to_string(&parsed).unwrap();
    assert!(json.contains("autoHideOnBlur"));
    assert!(json.contains("heightFraction"));
}
