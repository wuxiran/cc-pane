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
        bindings.insert("focus-pane-left".to_string(), "Ctrl+Alt+Left".to_string());
        bindings.insert("focus-pane-right".to_string(), "Ctrl+Alt+Right".to_string());
        bindings.insert("focus-pane-up".to_string(), "Ctrl+Alt+Up".to_string());
        bindings.insert("focus-pane-down".to_string(), "Ctrl+Alt+Down".to_string());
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

/// 聚焦窗格的旧默认（Alt+方向键）→ 新默认（Ctrl+Alt+方向键，mac 上即 ⌘⌥方向键）。
/// Alt+← / Alt+→ 让给全局「后退 / 前进」导航（Windows / Linux）。
const PANE_FOCUS_DEFAULT_MOVES: &[(&str, &str, &str)] = &[
    ("focus-pane-left", "Alt+Left", "Ctrl+Alt+Left"),
    ("focus-pane-right", "Alt+Right", "Ctrl+Alt+Right"),
    ("focus-pane-up", "Alt+Up", "Ctrl+Alt+Up"),
    ("focus-pane-down", "Alt+Down", "Ctrl+Alt+Down"),
];

impl ShortcutSettings {
    /// 一次性迁移（settings_version 升到 2 时调用）：还停在旧默认值的聚焦窗格绑定改到新默认；
    /// 用户自定义过的值不动。新键位已被别的动作占用时也不动，避免制造冲突。
    pub fn migrate_pane_focus_defaults(&mut self) {
        for (action, old_combo, new_combo) in PANE_FOCUS_DEFAULT_MOVES {
            if self.bindings.get(*action).map(String::as_str) != Some(*old_combo) {
                continue;
            }
            let taken = self
                .bindings
                .iter()
                .any(|(other, combo)| other != action && combo == new_combo);
            if !taken {
                self.bindings
                    .insert((*action).to_string(), (*new_combo).to_string());
            }
        }
    }
}

#[cfg(test)]
#[path = "shortcut_defaults_tests.rs"]
mod tests;
