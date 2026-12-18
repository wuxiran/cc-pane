use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// OrchestratorSettings 已拆到独立模块（settings.rs 触到行数棘轮上限），
// 在此重导出以保持既有 import 路径不变。
pub use super::notification_settings::{
    NotificationCompleteAction, NotificationDelivery, NotificationSettings,
};
pub use super::orchestrator_settings::OrchestratorSettings;
pub use super::performance_settings::PerformanceSettings;
pub use super::quick_terminal_settings::QuickTerminalSettings;

mod ccchan;
mod cli;
mod general;
mod proxy;
mod terminal;
mod voice;
mod wallpaper;
mod web_access;

pub use ccchan::{
    CCChanAppearance, CCChanOrbSort, CCChanSettings, CCCHAN_PET_SIZE_MAX, CCCHAN_PET_SIZE_MIN,
};
pub use cli::{AccountDirSettings, CliAccountDirs, CliLauncherOverride, CliLauncherSettings};
pub use general::{AgentBrowser, GeneralSettings, SearchScope, TipsSettings, UpdateSettings};
pub use proxy::ProxySettings;
pub use terminal::{
    TerminalSettings, DEFAULT_DAEMON_ORPHAN_TTL_MINUTES, MAX_DAEMON_ORPHAN_TTL_MINUTES,
};
pub use voice::{
    VoiceMicrophone, VoiceSettings, VOICE_CUSTOM_WORDS_LIMIT, VOICE_CUSTOM_WORD_MAX_CHARS,
    VOICE_LOCAL_MODELS,
};
pub use wallpaper::{WallpaperOverrideConfig, WallpaperSettings};
pub use web_access::{TailscaleCredentialMode, WebAccessSettings};

const SETTINGS_VERSION_AUTO_ADOPT_DEFAULT_ON: u32 = 1;
/// v2：聚焦窗格默认键从 Alt+方向键 移到 Ctrl+Alt+方向键（Alt+← / → 让给后退 / 前进）。
const SETTINGS_VERSION_PANE_FOCUS_CTRL_ALT: u32 = 2;

/// 应用设置
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    /// 配置语义版本。v1 将 daemon 会话自动认领从实验性默认关闭提升为默认开启。
    #[serde(default)]
    pub settings_version: u32,
    #[serde(default)]
    pub proxy: ProxySettings,
    #[serde(default)]
    pub theme: ThemeSettings,
    #[serde(default)]
    pub terminal: TerminalSettings,
    #[serde(default)]
    pub shortcuts: ShortcutSettings,
    #[serde(default)]
    pub general: GeneralSettings,
    #[serde(default)]
    pub local_history: LocalHistorySettings,
    #[serde(default)]
    pub notification: NotificationSettings,
    #[serde(default)]
    pub update: UpdateSettings,
    #[serde(default)]
    pub tips: TipsSettings,
    #[serde(default)]
    pub screenshot: ScreenshotSettings,
    #[serde(default)]
    pub quick_terminal: QuickTerminalSettings,
    #[serde(default)]
    pub voice: VoiceSettings,
    #[serde(default)]
    pub ccchan: CCChanSettings,
    #[serde(default)]
    pub cli_launchers: CliLauncherSettings,
    /// 额外账号目录，按 CLI id 存。
    #[serde(default)]
    pub account_dirs: AccountDirSettings,
    #[serde(default)]
    pub layout_switcher: LayoutSwitcherSettings,
    #[serde(default)]
    pub main_window: MainWindowSettings,
    #[serde(default)]
    pub web_access: WebAccessSettings,
    #[serde(default)]
    pub orchestrator: OrchestratorSettings,
    #[serde(default)]
    pub wallpaper: WallpaperSettings,
    #[serde(default)]
    pub im: ImSettings,
    #[serde(default)]
    pub experimental: ExperimentalSettings,
    /// 性能专项（docs/107）：构建并行度 / Codex 轻量 / 门禁 / 台账 / WSL 配额 / 停泊。
    #[serde(default)]
    pub performance: PerformanceSettings,
    /// Agent Chat（ACP / Codex App Server）偏好。
    #[serde(default)]
    pub agent_chat: AgentChatSettings,
    /// 隐私与安全（设置 → 隐私）。全部默认关闭。
    #[serde(default)]
    pub privacy: PrivacySettings,
}

/// Agent Chat 偏好。老配置无此节时全部取默认（serde default）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentChatSettings {
    /// 「Codex」引擎始终走 ACP 兼容模式（codex-acp 桥），不尝试原生 App Server。
    /// 只影响新会话：续接已有会话时沿用该会话落盘的引擎（见 acp_chat_commands::launch）。
    #[serde(default)]
    pub codex_force_acp: bool,
}

/// 隐私与安全开关。**全部默认关闭，Dev 构建也一样**（不走实验功能那套 Dev 默认全开）：
/// 这些功能会真实调用模型、或改动 CLI 的请求链路，用户在「设置 → 隐私」明确打开才生效，
/// 关着时界面上不出现任何入口。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacySettings {
    /// 中转纯度检测：供应商卡片 / 首页 Agent 行的标记、标签页右键「检测中转纯度」。
    /// 只测 API key 账号，订阅登录账号永不探测。
    #[serde(default)]
    pub channel_purity: bool,
    /// 统一关闭 Agent 遥测：用供应商的 API key 账号启动时注入各 CLI 官方的关遥测 /
    /// 错误上报变量（见 `provider_service::telemetry`）。登录账号、系统默认不注入。
    #[serde(default)]
    pub disable_telemetry: bool,
    /// 截图隐藏账号：账号名、邮箱、中转域名等一律打码。只影响本机界面显示。
    #[serde(default)]
    pub hide_accounts: bool,
    /// 脱敏网关（docs/117）：本机 Claude Code / Codex 的 API key 会话先经本机网关，请求体里的
    /// 密钥类内容换成占位符再转发。订阅登录账号、WSL / SSH、其他 CLI 一律不走。
    #[serde(default)]
    pub redact_gateway: bool,
}

/// 实验功能开关。Release 默认全关，用户在「设置 → 实验功能」显式勾选后入口才
/// 出现；Dev 实例（debug build，与数据目录/identifier 同一套 `cfg!(debug_assertions)`
/// 隔离）默认全开——开发者天天要用这些页面，不该每次清配置后再去勾。
///
/// 每个字段都走 `default_experimental_flag`（老 config.toml 无此节或缺键时）。
/// 功能转正时把开关删掉即可——UI 侧 `useExperimentalFeature` 的调用点随之删除。
/// 刻意不加 `deny_unknown_fields`：已下线开关（如 `dramaStudio` / `librarySpace`）
/// 残留在老配置里时必须照常加载、静默忽略。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentalSettings {
    /// Skill 市场（活动栏 Store 入口 + 全屏页 + 各处「从市场安装」区块）。
    #[serde(default = "default_experimental_flag")]
    pub skill_market: bool,
}

/// Dev（debug）构建 = true，Release = false。
pub fn default_experimental_flag() -> bool {
    cfg!(debug_assertions)
}

impl Default for ExperimentalSettings {
    fn default() -> Self {
        Self {
            skill_market: default_experimental_flag(),
        }
    }
}

/// IM 外推通知设置（钉钉/企业微信/飞书等群机器人）。
///
/// 与桌面通知（NotificationSettings）刻意分离：`only_when_unfocused` 对 IM
/// 语义相反——用户不在电脑前才最需要 IM 推送，故默认聚焦时也推。
/// 渠道凭证沿用 config.toml 明文现状（与 Provider API key 同级）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImSettings {
    #[serde(default)]
    pub enabled: bool,
    /// 窗口聚焦时是否仍外推（默认 true；关掉后聚焦时跳过外推）
    #[serde(default = "default_true")]
    pub push_when_focused: bool,
    #[serde(default)]
    pub channels: Vec<cc_notify::ChannelConfig>,
}

impl Default for ImSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            push_when_focused: true,
            channels: Vec::new(),
        }
    }
}

/// Local History 全局设置。项目级配置只有在该开关开启时才生效。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalHistorySettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for LocalHistorySettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl AppSettings {
    pub fn merge_missing_defaults(&mut self) {
        if self.settings_version < SETTINGS_VERSION_AUTO_ADOPT_DEFAULT_ON {
            // 旧版本会把实验期开关的 false 写进完整 config.toml。只改字段默认值无法
            // 覆盖这些已落盘配置，因此在语义版本升级时统一开启一次。升级后用户再
            // 显式关闭会连同 settingsVersion=1 保存，后续加载不再被迁移覆盖。
            self.terminal.auto_adopt_daemon_sessions = true;
            self.settings_version = SETTINGS_VERSION_AUTO_ADOPT_DEFAULT_ON;
        }
        if self.settings_version < SETTINGS_VERSION_PANE_FOCUS_CTRL_ALT {
            // 只迁一次：升级后用户再手动改回 Alt+方向键，会连同 settingsVersion=2 保存，不再被覆盖。
            self.shortcuts.migrate_pane_focus_defaults();
            self.settings_version = SETTINGS_VERSION_PANE_FOCUS_CTRL_ALT;
        }
        self.theme.merge_missing_defaults();
        self.terminal.merge_missing_defaults();
        self.shortcuts.merge_missing_defaults();
        self.voice.merge_missing_defaults();
        self.ccchan.merge_missing_defaults();
        self.cli_launchers.merge_missing_defaults();
        self.account_dirs.normalize();
        self.web_access.merge_missing_defaults();
        self.orchestrator.merge_missing_defaults();
        self.wallpaper.merge_missing_defaults();
        self.quick_terminal.merge_missing_defaults();
        self.performance.merge_missing_defaults();
    }
}

/// 主题设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeSettings {
    pub mode: String, // theme preset id | "light" | "dark" | "system"
    #[serde(default = "default_theme_shape")]
    pub shape: String,
    /// 强调色跟随系统；关闭时用主题自带的强调色。
    #[serde(default)]
    pub system_accent: bool,
    /// 主窗口系统材质（vibrancy / Mica）。缺省按平台决定，重启后生效。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_material: Option<bool>,
}

fn default_theme_shape() -> String {
    "soft".to_string()
}

impl ThemeSettings {
    pub fn merge_missing_defaults(&mut self) {
        if !matches!(
            self.shape.as_str(),
            "soft" | "slab" | "sharp" | "glass" | "panel" | "carbon"
        ) {
            self.shape = default_theme_shape();
        }
    }
}

/// 快捷键设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutSettings {
    pub bindings: HashMap<String, String>, // actionId -> keyCombo
}

/// 已下线的快捷键 action：老 config.toml 里可能还存着它们的绑定（迷你模式已删除）。
/// 加载时剔除，避免前端设置页出现孤儿行、按键冲突检测误报（如 Ctrl+M）。
const RETIRED_SHORTCUT_ACTIONS: &[&str] = &["toggle-mini-mode"];

impl ShortcutSettings {
    pub fn merge_missing_defaults(&mut self) {
        for retired in RETIRED_SHORTCUT_ACTIONS {
            self.bindings.remove(*retired);
        }
        let defaults = Self::default();
        for (action_id, key_combo) in defaults.bindings {
            // 键存在即尊重用户值——包括空串（设置页「清除绑定」= 主动解绑）。
            if self.bindings.contains_key(&action_id) {
                continue;
            }
            if self.bindings.iter().any(|(existing_action_id, value)| {
                value == &key_combo
                    && !shortcut_contexts_are_disjoint(existing_action_id, &action_id)
            }) {
                continue;
            }
            self.bindings.insert(action_id, key_combo);
        }
    }
}

fn shortcut_contexts_are_disjoint(first: &str, second: &str) -> bool {
    matches!(
        (first, second),
        ("split-down", "terminal-zoom-out") | ("terminal-zoom-out", "split-down")
    )
}

/// 截图设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotSettings {
    pub shortcut: String,
    pub retention_days: u32,
}

/// 主窗口几何状态。
///
/// tauri.conf.json 里写死 `maximized: true`，于是每次启动都满屏，
/// 用户把窗口拖小、下次启动又变回去——没有任何记忆。
/// 这里按 `LayoutSwitcherSettings` 的既有模式持久化，不引新依赖。
///
/// 全部字段可缺失：老配置读进来即「未记录过」，回落 tauri.conf.json 的首启行为。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MainWindowSettings {
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    /// 上次退出时是否处于最大化。None = 从未记录，按首启默认（最大化）。
    #[serde(default)]
    pub maximized: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSwitcherSettings {
    #[serde(default)]
    pub window_x: Option<f64>,
    #[serde(default)]
    pub window_y: Option<f64>,
    #[serde(default)]
    pub pinned: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ThemeSettings {
    fn default() -> Self {
        Self {
            system_accent: false,
            system_material: None,
            mode: "dark".to_string(),
            shape: default_theme_shape(),
        }
    }
}

impl Default for ScreenshotSettings {
    fn default() -> Self {
        Self {
            shortcut: if cfg!(debug_assertions) {
                "Ctrl+Alt+Shift+S".to_string() // dev 用不同的默认快捷键，避免与 release 冲突
            } else {
                "Ctrl+Shift+S".to_string()
            },
            retention_days: 7,
        }
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
