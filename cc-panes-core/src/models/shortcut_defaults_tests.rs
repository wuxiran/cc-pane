use super::*;

#[test]
fn copy_ccp_id_defaults_to_f1() {
    let bindings = ShortcutSettings::default().bindings;
    assert_eq!(bindings.get("copy-ccp-id"), Some(&"F1".to_string()));
}

#[test]
fn merge_missing_defaults_backfills_copy_ccp_id_for_old_config() {
    // 老配置：没有 copy-ccp-id 键，合并后回落到默认 F1。
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("new-tab".to_string(), "Ctrl+T".to_string())]),
    };
    settings.merge_missing_defaults();
    assert_eq!(
        settings.bindings.get("copy-ccp-id"),
        Some(&"F1".to_string())
    );
}

#[test]
fn merge_missing_defaults_keeps_user_owned_f1() {
    // 用户已把 F1 绑给别的动作：不抢键，copy-ccp-id 留空由用户自行设置。
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("toggle-sidebar".to_string(), "F1".to_string())]),
    };
    settings.merge_missing_defaults();
    assert!(!settings.bindings.contains_key("copy-ccp-id"));
    assert_eq!(
        settings.bindings.get("toggle-sidebar"),
        Some(&"F1".to_string())
    );
}

#[test]
fn merge_missing_defaults_keeps_user_cleared_binding_empty() {
    // 用户在设置页清除了 F1：空串表示「已解绑」，不得被回填成默认值。
    let mut settings = ShortcutSettings {
        bindings: HashMap::from([("copy-ccp-id".to_string(), String::new())]),
    };
    settings.merge_missing_defaults();
    assert_eq!(settings.bindings.get("copy-ccp-id"), Some(&String::new()));
    // 其他缺键照常补齐
    assert_eq!(
        settings.bindings.get("new-tab"),
        Some(&"Ctrl+T".to_string())
    );
}
