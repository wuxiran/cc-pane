//! 快捷键默认绑定表：从 settings.rs 拆出（settings.rs 已远超行数上限）。
//!
//! 前端同口径表在 `web/stores/shortcutDefaults.ts`，两边需保持一致。
//! 老配置缺键时由 [`ShortcutSettings::merge_missing_defaults`] 按此表补齐。
//! 值为空串表示用户在设置页「清除绑定」：键仍在，合并时不回填默认值。

use std::collections::HashMap;

use super::settings::ShortcutSettings;

impl Default for ShortcutSettings {
    fn default() -> Self {
        let mut bindings = HashMap::new();
        bindings.insert("toggle-sidebar".to_string(), "Ctrl+B".to_string());
        bindings.insert("toggle-fullscreen".to_string(), "F11".to_string());
        bindings.insert("new-tab".to_string(), "Ctrl+T".to_string());
        bindings.insert("close-tab".to_string(), "Ctrl+W".to_string());
        bindings.insert("reopen-closed-tab".to_string(), "Ctrl+Shift+T".to_string());
        bindings.insert("settings".to_string(), "Ctrl+,".to_string());
        bindings.insert("command-palette".to_string(), "Ctrl+K".to_string());
        bindings.insert("shortcut-cheatsheet".to_string(), "Ctrl+/".to_string());
        bindings.insert("toggle-layouts".to_string(), "Ctrl+Alt+L".to_string());
        bindings.insert("split-right".to_string(), "Ctrl+\\".to_string());
        bindings.insert("split-down".to_string(), "Ctrl+-".to_string());
        bindings.insert("focus-pane-left".to_string(), "Alt+Left".to_string());
        bindings.insert("focus-pane-right".to_string(), "Alt+Right".to_string());
        bindings.insert("focus-pane-up".to_string(), "Alt+Up".to_string());
        bindings.insert("focus-pane-down".to_string(), "Alt+Down".to_string());
        bindings.insert("next-tab".to_string(), "Ctrl+Tab".to_string());
        bindings.insert("prev-tab".to_string(), "Ctrl+Shift+Tab".to_string());
        bindings.insert("terminal-zoom-in".to_string(), "Ctrl+=".to_string());
        bindings.insert("terminal-zoom-out".to_string(), "Ctrl+-".to_string());
        bindings.insert("terminal-zoom-reset".to_string(), "Ctrl+0".to_string());
        bindings.insert("voice-input".to_string(), "Ctrl+Alt+M".to_string());
        // 复制当前标签的 CCP ID（tabId，message_tab 的稳定地址）。
        bindings.insert("copy-ccp-id".to_string(), "F1".to_string());
        for i in 1..=9 {
            bindings.insert(format!("switch-tab-{}", i), format!("Ctrl+{}", i));
        }
        for i in 1..=9 {
            bindings.insert(format!("switch-layout-{}", i), format!("Alt+{}", i));
        }
        // 右侧面板：显示/隐藏 + 按竖栏顺序切视图（mac 上即 ⌘⌥B / ⌘⌥1..9）。
        bindings.insert("toggle-right-dock".to_string(), "Ctrl+Alt+B".to_string());
        for i in 1..=9 {
            bindings.insert(format!("focus-dock-view-{}", i), format!("Ctrl+Alt+{}", i));
        }
        Self { bindings }
    }
}

#[cfg(test)]
mod tests {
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
}
