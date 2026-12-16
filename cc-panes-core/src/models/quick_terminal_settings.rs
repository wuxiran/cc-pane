//! F1 全局快捷终端（Quake 式下拉）设置 — docs/105。
//!
//! 从 `models::settings` 拆出：settings.rs 已触到行数棘轮上限，新增设置项一律
//! 往外拆而不是继续堆（见 `orchestrator_settings.rs` 同范式）。仍由
//! `models::settings` 重导出，调用方 import 路径不变。

use serde::{Deserialize, Serialize};

/// 快捷终端窗口高度占主显示器高度比例的 clamp 下限。
pub const MIN_HEIGHT_FRACTION: f64 = 0.15;
/// 快捷终端窗口高度占主显示器高度比例的 clamp 上限。
pub const MAX_HEIGHT_FRACTION: f64 = 0.85;

fn default_enabled() -> bool {
    true
}

fn default_auto_hide_on_blur() -> bool {
    true
}

fn default_height_fraction() -> f64 {
    0.4
}

fn default_shortcut() -> String {
    // dev 用不同默认键，避免与同时运行的 release 实例抢同一全局热键
    // （与 ScreenshotSettings 同一套 cfg!(debug_assertions) 隔离）。
    if cfg!(debug_assertions) {
        "Ctrl+Alt+Shift+Q".to_string()
    } else {
        "Ctrl+Alt+Q".to_string()
    }
}

/// F1 全局快捷终端设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickTerminalSettings {
    /// 是否启用全局热键 toggle 快捷终端。默认开启（P0 开箱即用）。
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 全局热键（tauri global-shortcut 可解析格式，如 "Ctrl+Alt+Q"）。
    #[serde(default = "default_shortcut")]
    pub shortcut: String,
    /// 窗口失焦时自动收起（Quake 经典行为）。默认开启。
    #[serde(default = "default_auto_hide_on_blur")]
    pub auto_hide_on_blur: bool,
    /// 窗口高度占主显示器高度比例，clamp 到 [MIN_HEIGHT_FRACTION, MAX_HEIGHT_FRACTION]。
    #[serde(default = "default_height_fraction")]
    pub height_fraction: f64,
}

impl Default for QuickTerminalSettings {
    fn default() -> Self {
        Self {
            enabled: default_enabled(),
            shortcut: default_shortcut(),
            auto_hide_on_blur: default_auto_hide_on_blur(),
            height_fraction: default_height_fraction(),
        }
    }
}

impl QuickTerminalSettings {
    /// 老 config.toml 缺键 / 越界时回落到合理默认（与 OrchestratorSettings 同范式）。
    pub fn merge_missing_defaults(&mut self) {
        if !self.height_fraction.is_finite() {
            self.height_fraction = default_height_fraction();
        }
        self.height_fraction = self
            .height_fraction
            .clamp(MIN_HEIGHT_FRACTION, MAX_HEIGHT_FRACTION);
        if self.shortcut.trim().is_empty() {
            self.shortcut = default_shortcut();
        }
    }
}

#[cfg(test)]
#[path = "quick_terminal_settings_tests.rs"]
mod tests;
