//! 通知设置（从 settings.rs 拆出，避免主模型文件继续膨胀）。
//!
//! 兼容性约定：旧 config.toml 只有 `enabled / onExit / onWaitingInput /
//! onlyWhenUnfocused` 四个字段，缺失的新字段必须能补默认值正常反序列化。
//! `onComplete` 的默认值特殊：旧版「完成」(turn_end) 挂在 `onWaitingInput` 开关下，
//! 缺字段时沿用旧开关的值，避免关掉过「等待输入」的老用户升级后突然收到完成通知。

use serde::{Deserialize, Serialize};

/// 通知送达方式。未知取值（更新版本写入后回退到旧版本）按默认值处理，不让整份配置解析失败。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "String")]
pub enum NotificationDelivery {
    /// 系统通知（旧行为）。
    System,
    /// 独立置顶卡片窗口（新默认）。
    #[default]
    Popup,
    /// 系统通知 + 卡片窗口。
    Both,
}

impl NotificationDelivery {
    pub fn includes_system(self) -> bool {
        matches!(self, Self::System | Self::Both)
    }

    pub fn includes_popup(self) -> bool {
        matches!(self, Self::Popup | Self::Both)
    }
}

/// 任务完成时的动作。未知取值按默认值处理。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "String")]
pub enum NotificationCompleteAction {
    /// 只弹卡片（默认）。
    #[default]
    Card,
    /// 直接把该会话的终端标签弹成独立窗口（已弹出则聚焦）。
    PopOutTerminal,
}

impl From<String> for NotificationDelivery {
    fn from(value: String) -> Self {
        match value.as_str() {
            "system" => Self::System,
            "both" => Self::Both,
            "popup" => Self::Popup,
            _ => Self::default(),
        }
    }
}

impl From<String> for NotificationCompleteAction {
    fn from(value: String) -> Self {
        match value.as_str() {
            "popOutTerminal" => Self::PopOutTerminal,
            "card" => Self::Card,
            _ => Self::default(),
        }
    }
}

/// 通知设置
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "NotificationSettingsWire")]
pub struct NotificationSettings {
    pub enabled: bool,
    /// 会话退出 / 出错时通知。
    pub on_exit: bool,
    pub on_waiting_input: bool,
    pub only_when_unfocused: bool,
    /// 任务（一轮回复）完成时通知。旧版复用 `on_waiting_input`，现独立。
    pub on_complete: bool,
    pub delivery: NotificationDelivery,
    pub complete_action: NotificationCompleteAction,
    /// 卡片窗口跟随用户切换桌面 / 屏幕。默认关：只出现在主窗口所在的桌面。
    pub popup_follow_desktop: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            on_exit: true,
            on_waiting_input: true,
            only_when_unfocused: true,
            on_complete: true,
            delivery: NotificationDelivery::default(),
            complete_action: NotificationCompleteAction::default(),
            popup_follow_desktop: false,
        }
    }
}

/// 反序列化中间形态：每个字段都可缺省，缺省值在 `From` 里统一补齐。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotificationSettingsWire {
    enabled: Option<bool>,
    on_exit: Option<bool>,
    on_waiting_input: Option<bool>,
    only_when_unfocused: Option<bool>,
    on_complete: Option<bool>,
    #[serde(default)]
    delivery: NotificationDelivery,
    #[serde(default)]
    complete_action: NotificationCompleteAction,
    #[serde(default)]
    popup_follow_desktop: bool,
}

impl From<NotificationSettingsWire> for NotificationSettings {
    fn from(wire: NotificationSettingsWire) -> Self {
        let defaults = Self::default();
        let on_waiting_input = wire.on_waiting_input.unwrap_or(defaults.on_waiting_input);
        Self {
            enabled: wire.enabled.unwrap_or(defaults.enabled),
            on_exit: wire.on_exit.unwrap_or(defaults.on_exit),
            on_waiting_input,
            only_when_unfocused: wire
                .only_when_unfocused
                .unwrap_or(defaults.only_when_unfocused),
            // 旧配置没有 onComplete：完成通知过去受 onWaitingInput 管，沿用它的值。
            on_complete: wire.on_complete.unwrap_or(on_waiting_input),
            delivery: wire.delivery,
            complete_action: wire.complete_action,
            popup_follow_desktop: wire.popup_follow_desktop,
        }
    }
}

#[cfg(test)]
#[path = "notification_settings_tests.rs"]
mod tests;
