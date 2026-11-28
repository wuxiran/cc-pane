use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// OrchestratorSettings 已拆到独立模块（settings.rs 触到行数棘轮上限），
// 在此重导出以保持既有 import 路径不变。
pub use super::orchestrator_settings::OrchestratorSettings;
pub use super::performance_settings::PerformanceSettings;
pub use super::quick_terminal_settings::QuickTerminalSettings;

const DEFAULT_TERMINAL_FONT_SIZE: u16 = 15;
const MIN_TERMINAL_FONT_SIZE: u16 = 10;
const MAX_TERMINAL_FONT_SIZE: u16 = 32;
const DEFAULT_WEB_ACCESS_PORT: u16 = 18080;
const WEB_PASSWORD_HASH_ITERATIONS: usize = 120_000;
const SETTINGS_VERSION_AUTO_ADOPT_DEFAULT_ON: u32 = 1;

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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExperimentalSettings {
    /// 短剧制作台（活动栏 Clapperboard 入口 + DramaStudio 全屏页 + 批量转绘）。
    /// 独立于媒体工作台开关，便于单独下线重构。
    #[serde(default = "default_experimental_flag")]
    pub drama_studio: bool,
    /// Skill 市场（活动栏 Store 入口 + 全屏页 + 各处「从市场安装」区块）。
    #[serde(default = "default_experimental_flag")]
    pub skill_market: bool,
    /// 资料空间（docs/108：活动栏 Library 入口，一键建素材库并拉起素材助手）。
    #[serde(default = "default_experimental_flag")]
    pub library_space: bool,
}

/// Dev（debug）构建 = true，Release = false。
pub fn default_experimental_flag() -> bool {
    cfg!(debug_assertions)
}

impl Default for ExperimentalSettings {
    fn default() -> Self {
        Self {
            drama_studio: default_experimental_flag(),
            skill_market: default_experimental_flag(),
            library_space: default_experimental_flag(),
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
        self.theme.merge_missing_defaults();
        self.terminal.merge_missing_defaults();
        self.shortcuts.merge_missing_defaults();
        self.voice.merge_missing_defaults();
        self.ccchan.merge_missing_defaults();
        self.cli_launchers.merge_missing_defaults();
        self.web_access.merge_missing_defaults();
        self.orchestrator.merge_missing_defaults();
        self.wallpaper.merge_missing_defaults();
        self.quick_terminal.merge_missing_defaults();
        self.performance.merge_missing_defaults();
    }
}

/// 主区壁纸设置。
///
/// 每个字段都必须带 `#[serde(default)]`：老 config.toml 不含 [wallpaper] 子键时
/// 反序列化要能整体回落默认，缺任何一个 default 都会让老配置升级直接失败。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperSettings {
    #[serde(default)]
    pub enabled: bool,
    /// "none" | "image" | "video"
    #[serde(default = "default_wallpaper_kind")]
    pub kind: String,
    /// wallpapers_dir 下的相对文件名（受控 uuid 文件名），不存绝对路径
    #[serde(default)]
    pub file: Option<String>,
    /// "cover" | "contain" | "tile" | "center"
    #[serde(default = "default_wallpaper_fit")]
    pub fit: String,
    /// 媒体层不透明度 0.1..=1
    #[serde(default = "default_wallpaper_opacity")]
    pub opacity: f64,
    /// 高斯模糊半径 px 0..=64
    #[serde(default)]
    pub blur: f64,
    /// 压暗遮罩不透明度 0..=0.9
    #[serde(default = "default_wallpaper_dim")]
    pub dim: f64,
    /// 终端背景不透明度 0..=1（1 = 不透明走原路径；0 = 全透明，字直接浮在壁纸上）
    #[serde(default = "default_wallpaper_terminal_opacity")]
    pub terminal_opacity: f64,
    /// 面板玻璃模糊 px 0..=24：壁纸激活时面板背景变透明，面板自身的
    /// `backdrop-filter: blur(--app-glass-blur)` 会直接糊在壁纸上（视频会被糊没）。
    /// 这个值在壁纸激活时接管该 token，默认 0 = 壁纸之上不再叠玻璃模糊。
    #[serde(default)]
    pub glass_blur: f64,
    #[serde(default)]
    pub video: WallpaperVideoSettings,
    #[serde(default)]
    pub music: WallpaperMusicSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperVideoSettings {
    #[serde(default = "default_true")]
    pub autoplay: bool,
    /// 0.25..=2.0
    #[serde(default = "default_wallpaper_playback_rate")]
    pub playback_rate: f64,
    #[serde(default = "default_true")]
    pub pause_when_unfocused: bool,
    /// "auto" | "always" | "never"
    #[serde(default = "default_wallpaper_power_saver")]
    pub power_saver: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperMusicSettings {
    #[serde(default)]
    pub enabled: bool,
    /// wallpapers_dir 下的相对文件名
    #[serde(default)]
    pub file: Option<String>,
    /// 0..=1
    #[serde(default = "default_wallpaper_music_volume")]
    pub volume: f64,
    #[serde(default = "default_true")]
    pub loop_playback: bool,
    #[serde(default = "default_true")]
    pub autoplay: bool,
    /// 失焦是否暂停。**独立于 video.pauseWhenUnfocused**：BGM 属全局氛围，
    /// 切走窗口未必想停，所以默认 false（老配置升级后音乐不再随失焦暂停）。
    #[serde(default)]
    pub pause_when_unfocused: bool,
    /// 用视频壁纸自带的音轨当 BGM（仅 kind=video 有意义），忽略 `file`。
    ///
    /// 实现走**独立 audio 元素喂同一个文件**，不给 `<video>` 解除静音：
    /// 有声 video 的 autoplay 会被浏览器拒掉（整个视频停在首帧），
    /// 且省电策略一暂停视频声音就断。独立 audio 才能复用音乐的手势兜底与暂停规则。
    #[serde(default)]
    pub use_video_audio: bool,
}

/// 工作空间壁纸覆盖配置：**每个字段都是 Option**，未设 = 回落全局。
///
/// 不能复用 `WallpaperSettings`：它每个字段都带 `serde(default)`，部分覆盖一旦
/// 经 Rust 反序列化就会被补成完整对象写回 workspace.json，
/// 「未设字段回落全局」的语义会在第一次保存后永久失效。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperOverrideConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blur: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glass_blur: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<WallpaperVideoOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<WallpaperMusicOverride>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperVideoOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoplay: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_when_unfocused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_saver: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperMusicOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_playback: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoplay: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_when_unfocused: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_video_audio: Option<bool>,
}

impl Default for WallpaperSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: default_wallpaper_kind(),
            file: None,
            fit: default_wallpaper_fit(),
            opacity: default_wallpaper_opacity(),
            blur: 0.0,
            dim: default_wallpaper_dim(),
            terminal_opacity: default_wallpaper_terminal_opacity(),
            glass_blur: 0.0,
            video: WallpaperVideoSettings::default(),
            music: WallpaperMusicSettings::default(),
        }
    }
}

impl Default for WallpaperVideoSettings {
    fn default() -> Self {
        Self {
            autoplay: true,
            playback_rate: default_wallpaper_playback_rate(),
            pause_when_unfocused: true,
            power_saver: default_wallpaper_power_saver(),
        }
    }
}

impl Default for WallpaperMusicSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            file: None,
            volume: default_wallpaper_music_volume(),
            loop_playback: true,
            autoplay: true,
            pause_when_unfocused: false,
            use_video_audio: false,
        }
    }
}

impl WallpaperSettings {
    pub fn merge_missing_defaults(&mut self) {
        if !matches!(self.kind.as_str(), "none" | "image" | "video") {
            self.kind = default_wallpaper_kind();
        }
        if !matches!(self.fit.as_str(), "cover" | "contain" | "tile" | "center") {
            self.fit = default_wallpaper_fit();
        }
        if !self.opacity.is_finite() || !(0.1..=1.0).contains(&self.opacity) {
            self.opacity = default_wallpaper_opacity();
        }
        if !self.blur.is_finite() || !(0.0..=64.0).contains(&self.blur) {
            self.blur = 0.0;
        }
        if !self.dim.is_finite() || !(0.0..=0.9).contains(&self.dim) {
            self.dim = default_wallpaper_dim();
        }
        if !self.terminal_opacity.is_finite() || !(0.0..=1.0).contains(&self.terminal_opacity) {
            self.terminal_opacity = default_wallpaper_terminal_opacity();
        }
        if !self.glass_blur.is_finite() || !(0.0..=24.0).contains(&self.glass_blur) {
            self.glass_blur = 0.0;
        }
        if !self.video.playback_rate.is_finite()
            || !(0.25..=2.0).contains(&self.video.playback_rate)
        {
            self.video.playback_rate = default_wallpaper_playback_rate();
        }
        if !matches!(self.video.power_saver.as_str(), "auto" | "always" | "never") {
            self.video.power_saver = default_wallpaper_power_saver();
        }
        if !self.music.volume.is_finite() || !(0.0..=1.0).contains(&self.music.volume) {
            self.music.volume = default_wallpaper_music_volume();
        }
    }
}

fn default_wallpaper_kind() -> String {
    "none".to_string()
}

fn default_wallpaper_fit() -> String {
    "cover".to_string()
}

fn default_wallpaper_opacity() -> f64 {
    1.0
}

fn default_wallpaper_dim() -> f64 {
    0.35
}

fn default_wallpaper_terminal_opacity() -> f64 {
    0.85
}

fn default_wallpaper_playback_rate() -> f64 {
    1.0
}

fn default_wallpaper_power_saver() -> String {
    "auto".to_string()
}

fn default_wallpaper_music_volume() -> f64 {
    0.5
}

/// 代理设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxySettings {
    pub enabled: bool,
    pub proxy_type: String, // "http" | "socks5"
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub no_proxy: Option<String>,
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

/// 终端设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSettings {
    pub font_size: u16,
    pub font_family: String,
    pub cursor_style: String, // "block" | "underline" | "bar"
    pub cursor_blink: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_foreground: Option<String>,
    /// UI-only gate; each completed task must also explicitly opt in. Never kills a PTY.
    #[serde(default)]
    pub auto_close_completed_tasks: bool,
    pub scrollback: u32,
    /// 终端主题: "followApp" | "dark" | "light"
    #[serde(default = "default_terminal_theme_mode")]
    pub theme_mode: String,
    /// 终端渲染器: "auto" | "webgl" | "dom"
    #[serde(default = "default_terminal_renderer_mode")]
    pub renderer_mode: String,
    /// 按 CLI 覆盖终端缓冲模式: cliToolId -> "strip"(剥 alt-screen 保滚动历史) | "native"(原样透传)。
    /// None/缺省时前端按内置默认(claude=strip, 其余=native), 见 docs/73 §2.x。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_buffer_modes: Option<std::collections::HashMap<String, String>>,
    /// Display context usage indicators in terminal status bars.
    #[serde(default = "default_true")]
    pub show_context_usage: bool,
    /// 启动 Claude 前自动信任已登记的项目与工作空间，不再弹目录信任确认。默认关闭。
    #[serde(default)]
    pub auto_trust_registered_projects: bool,
    /// Display the bottom status bar of each terminal tab. When off, the whole
    /// status bar (cli label / model / effort / context usage / project path)
    /// collapses and the tab gains the vertical space.
    #[serde(default = "default_true")]
    pub show_status_bar: bool,
    /// Show the per-session task queue and allow backend automatic dispatch.
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_bool_default_true"
    )]
    pub task_queue_enabled: bool,
    /// Show local file and directory paths in terminal output as clickable links.
    #[serde(default = "default_true")]
    pub path_links_enabled: bool,
    /// 用户选择的 Shell ID（如 "pwsh", "cmd", "git-bash"），None 表示自动探测
    #[serde(default)]
    pub shell: Option<String>,
    /// 禁用 ConPTY 输出 sanitize（默认 true，即禁用 sanitize，因为 dwFlags=0 已解决根本问题）
    #[serde(default)]
    pub disable_conpty_sanitize: Option<bool>,
    /// 启用旧版 resume id backfill（扫目录按 mtime 猜测，已被确定性绑定取代）。
    /// 默认 false；仅排障时打开。过渡一两个版本后整套 backfill 将移除。
    #[serde(default)]
    pub resume_id_backfill_enabled: Option<bool>,
    /// 终端会话共享：PTY 托管到 cc-panes-daemon 独立进程，桌面与 Web/移动端
    /// 附着同一批活会话（"无缝接力"）。重启应用生效。默认开启，让远程镜像开箱即用；
    /// 环境变量 CCPANES_TERMINAL_DAEMON 仍可覆盖强制开启（排障用）。
    #[serde(default = "default_daemon_enabled")]
    pub daemon_enabled: bool,
    /// daemon 孤儿会话过期时间（分钟）：会话无人查看（无 WS 订阅且无 HTTP 访问）
    /// 超过该时长后由 daemon 按先进先出回收。改动无需重启 daemon，
    /// 下一轮 sweep（约 60s）生效。要禁用回收请用 `daemon_orphan_reaper_disabled`，
    /// 历史值 0（旧默认"永不过期"）会在 merge_missing_defaults 中升为默认 TTL。
    #[serde(default = "default_daemon_orphan_ttl_minutes")]
    pub daemon_orphan_ttl_minutes: u32,
    /// 禁用 daemon 孤儿会话回收（true = 永不回收）。取代旧的"TTL=0 表示永不过期"语义。
    #[serde(default)]
    pub daemon_orphan_reaper_disabled: bool,
    /// 跨端快照覆盖的差集真杀开闸（默认 false = 只打 would-kill 观察日志）。
    /// 开闸前提：观察期零误报（与孤儿对账 GC 逐条互证），见 docs/78。
    #[serde(default)]
    pub snapshot_apply_kill_enabled: bool,
    /// 启动时自动认领 daemon 中的无主会话（docs/61 阶段 3）。
    ///
    /// 默认开启；严格 provenance、daemon generation、birth nonce 与原 leaf 锚点匹配
    /// 仍保持 fail-closed。设置页保留显式关闭入口。
    #[serde(default = "default_true")]
    pub auto_adopt_daemon_sessions: bool,
    /// 降低会话子进程的调度优先级，让 UI 永远抢得过窗格里的编译任务。
    ///
    /// 默认开启：空闲核照样跑满，不影响编译吞吐，只在争抢时让路（docs/71）。
    /// 关掉后所有会话与 CC-Panes 自身平级竞争，一个 `cargo build` 足以拖卡整机。
    #[serde(default = "default_true")]
    pub lower_session_priority: bool,
    /// agent 工作时阻止系统空闲休眠（显示器照常熄屏），全部空闲约 60 秒后释放。
    ///
    /// 功能性开关，默认开启。daemon 每轮轮询时重读 config.toml，改动无需重启。
    #[serde(default = "default_true")]
    pub keep_awake_while_working: bool,
    /// 会话 CPU 相对权重（1..=9，中性 5）。None / 5 表示不设。
    ///
    /// 刻意默认不设：目标是防失控，不是给正常工作设天花板。
    #[serde(default)]
    pub session_cpu_weight: Option<u8>,
    /// 分屏快捷键（Ctrl+\ / Ctrl+-）在终端聚焦时是否放行给终端（如 SIGQUIT）。
    /// 默认 false = 分屏优先（终端聚焦也触发分屏）；true = 恢复旧版透传行为。
    #[serde(default)]
    pub split_shortcut_passthrough: bool,
    /// 终端内联图片（OSC 1337 / iTerm inline image protocol + SIXEL，F7.4）。
    /// 默认 false = 关闭。@xterm/addon-image 仍是 beta 质量，且每个终端默认
    /// 持有 128MB 图片存储，多窗格场景内存放大明显；图片不会随休眠 VT 重放
    /// 恢复。故按可逆开关落地，前端用保守内存上限懒加载，详见 docs/105 F7.4。
    #[serde(default)]
    pub inline_images_enabled: bool,
}

/// 孤儿会话 TTL 上限：7 天
pub const MAX_DAEMON_ORPHAN_TTL_MINUTES: u32 = 7 * 24 * 60;

/// 孤儿会话 TTL 默认值：24 小时
pub const DEFAULT_DAEMON_ORPHAN_TTL_MINUTES: u32 = 24 * 60;

impl TerminalSettings {
    pub fn merge_missing_defaults(&mut self) {
        // An explicit historical default is still a user choice, not a migration marker.
        self.scrollback = self.scrollback.clamp(200, 100_000);
        if self.font_size < MIN_TERMINAL_FONT_SIZE || self.font_size > MAX_TERMINAL_FONT_SIZE {
            self.font_size = DEFAULT_TERMINAL_FONT_SIZE;
        }
        if !matches!(self.theme_mode.as_str(), "followApp" | "dark" | "light") {
            self.theme_mode = default_terminal_theme_mode();
        }
        if !matches!(self.renderer_mode.as_str(), "auto" | "webgl" | "dom") {
            self.renderer_mode = default_terminal_renderer_mode();
        }
        // 缓冲模式覆盖只认 strip/native；无效值整项剔除（前端对未知值也会回退默认，
        // 这里清掉是为了别让 config.toml 里积累脏值）。空表退化为 None。
        if let Some(modes) = &mut self.cli_buffer_modes {
            modes.retain(|_, mode| matches!(mode.as_str(), "strip" | "native"));
            if modes.is_empty() {
                self.cli_buffer_modes = None;
            }
        }
        // 旧默认 0 =“永不过期”已废弃：无法区分显式 0 与旧默认落盘的 0，
        // 一律升为默认 TTL；确要禁用的用户改用 daemon_orphan_reaper_disabled。
        if self.daemon_orphan_ttl_minutes == 0 {
            self.daemon_orphan_ttl_minutes = DEFAULT_DAEMON_ORPHAN_TTL_MINUTES;
        }
        if self.daemon_orphan_ttl_minutes > MAX_DAEMON_ORPHAN_TTL_MINUTES {
            self.daemon_orphan_ttl_minutes = MAX_DAEMON_ORPHAN_TTL_MINUTES;
        }
        // 越界的 CPU 权重 clamp 回合法区间而不是丢弃：手改过 config.toml 的用户
        // 不该因为写了个 0 就悄悄失去整项设置。
        if let Some(weight) = self.session_cpu_weight {
            self.session_cpu_weight = Some(weight.clamp(
                crate::models::resource_policy::CPU_WEIGHT_MIN,
                crate::models::resource_policy::CPU_WEIGHT_MAX,
            ));
        }
    }

    /// 汇成 PTY 层消费的资源策略。
    pub fn resource_policy(&self) -> crate::models::SessionResourcePolicy {
        crate::models::SessionResourcePolicy {
            lower_priority: self.lower_session_priority,
            cpu_weight: self.session_cpu_weight,
            // 效率模式不做默认策略：EcoQoS 逐进程下发、后生子进程不继承，只在用户点
            // "效率模式"或 W8 拿槽时按需开。
            eco_qos: false,
            // 通知水位由 create_session 按 [performance] 与物理内存现算，不在这里。
            memory_notify_bytes: None,
        }
    }
}

fn default_terminal_theme_mode() -> String {
    "followApp".to_string()
}

fn default_terminal_renderer_mode() -> String {
    "auto".to_string()
}

fn default_daemon_enabled() -> bool {
    true
}

fn default_daemon_orphan_ttl_minutes() -> u32 {
    DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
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

/// 通知设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettings {
    pub enabled: bool,
    pub on_exit: bool,
    pub on_waiting_input: bool,
    pub only_when_unfocused: bool,
}

/// 搜索范围
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub enum SearchScope {
    #[default]
    Workspace,
    FullDisk,
}

/// 通用设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneralSettings {
    #[serde(default = "default_close_to_tray")]
    pub close_to_tray: bool,
    pub auto_start: bool,
    pub language: String,
    #[serde(default)]
    pub data_dir: Option<String>,
    /// 记忆库文件路径；空则用 `<data_dir>/memory.db`。
    /// 记忆是用户知识，不该被 dev / release 的数据目录切成两份，dev 常把它指到正式库。
    #[serde(default)]
    pub memory_db_path: Option<String>,
    #[serde(default)]
    pub search_scope: SearchScope,
    /// 日志级别: "error" | "warn" | "info" | "debug" | "trace"
    #[serde(default = "default_log_level")]
    pub log_level: String,
    /// 新手引导是否已完成
    #[serde(default = "default_true")]
    pub onboarding_completed: bool,
    /// 默认 CLI 工具（用于自我对话等场景）: "claude" | "codex"
    #[serde(default = "default_cli_tool")]
    pub default_cli_tool: String,
    /// 页面顶部显示的常用启动项
    #[serde(default = "default_launch_favorites")]
    pub launch_favorites: Vec<String>,
    /// 工作空间右键菜单中隐藏非常用启动项
    #[serde(default)]
    pub hide_non_favorite_launch_actions: bool,
    /// 禁用 WSL 用量统计扫描（禁用后启动/定时/手动刷新都不再触碰 \\wsl$ 与 wsl.exe）
    #[serde(default)]
    pub disable_wsl_usage_scan: bool,
    /// 是否在状态栏显示整机 CPU 与内存占用。
    #[serde(default = "default_true")]
    pub show_system_resources: bool,
    /// 托盘菜单是否显示会话状态摘要与待处理会话区。
    #[serde(default = "default_true")]
    pub tray_show_session_status: bool,
    /// 托盘菜单待处理会话区最大条数。
    #[serde(default = "default_tray_max_pending_entries")]
    pub tray_max_pending_entries: u8,
    /// 托盘 tooltip 是否附带会话状态摘要。
    #[serde(default = "default_true")]
    pub tray_tooltip_summary: bool,
    /// 退出前（仍有运行会话时）是否需要前端确认。
    #[serde(default = "default_true")]
    pub tray_confirm_quit: bool,
}

/// 应用版本更新提示设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettings {
    #[serde(default = "default_true")]
    pub notify_enabled: bool,
    #[serde(default)]
    pub skipped_version: Option<String>,
    #[serde(default)]
    pub last_notified_at: Option<String>,
}

/// 低频功能提示设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TipsSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub last_shown_at: Option<String>,
    #[serde(default)]
    pub seen: Vec<String>,
    #[serde(default)]
    pub tried: Vec<String>,
    #[serde(default)]
    pub dismiss_run: u32,
    #[serde(default)]
    pub session_count: u32,
}

fn default_cli_tool() -> String {
    "claude".to_string()
}

fn default_close_to_tray() -> bool {
    !cfg!(target_os = "linux")
}

fn default_launch_favorites() -> Vec<String> {
    // 与前端 launchMenu.ts getDefaultSidebarFavoriteLaunchActionIds() 对齐。
    // 旧值 claude-local/codex-local 仅由前端 normalizeSidebarFavoriteLaunchActionIds()
    // 作为 legacy 兜底迁移，不再作为后端默认。
    vec![
        "terminal-default".to_string(),
        "claude-default".to_string(),
        "codex-default".to_string(),
    ]
}

fn default_log_level() -> String {
    "info".to_string()
}

/// 截图设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotSettings {
    pub shortcut: String,
    pub retention_days: u32,
}

/// 语音输入设置
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSettings {
    #[serde(default = "default_voice_provider")]
    pub provider: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub dashscope_api_key: String,
    /// Qwen-ASR OpenAI 兼容 API 地域: "cn" | "intl"
    #[serde(default = "default_voice_region")]
    pub region: String,
    #[serde(default = "default_voice_model")]
    pub model: String,
    #[serde(default)]
    pub mimo_api_key: String,
    #[serde(default = "default_voice_mimo_base_url")]
    pub mimo_base_url: String,
    #[serde(default = "default_voice_mimo_model")]
    pub mimo_model: String,
    /// 自定义 OpenAI 兼容 provider（/v1/audio/transcriptions multipart）。
    /// apiKey 允许为空——本地 whisper.cpp server / faster-whisper 无鉴权。
    #[serde(default)]
    pub custom_api_key: String,
    #[serde(default = "default_voice_custom_base_url")]
    pub custom_base_url: String,
    #[serde(default = "default_voice_custom_model")]
    pub custom_model: String,
    /// 录音先在前端转成 WAV 再发送（目标服务不支持 WebM 时开启）
    #[serde(default)]
    pub custom_prefer_wav: bool,
    /// 本地转写（provider = "local"）用的模型 id，见 src-tauri voice_local/catalog.rs
    #[serde(default = "default_voice_local_model")]
    pub local_model: String,
    /// 可选语种；为空时交给模型自动识别
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub enable_itn: bool,
    #[serde(default = "default_voice_max_record_seconds")]
    pub max_record_seconds: u32,
    /// 是否在终端右下角显示语音悬浮按钮（关闭后仍可用快捷键触发录音）
    #[serde(default = "default_true")]
    pub show_floating_button: bool,
    /// 麦克风优先级：录音用列表里第一个已连接的设备；deviceId "default" 代表系统默认。
    /// 空列表 = 系统默认。
    #[serde(default)]
    pub microphones: Vec<VoiceMicrophone>,
    /// 词典：人名、术语等，转写时作为上下文提示给服务（最多 100 条）。
    #[serde(default)]
    pub custom_words: Vec<String>,
    /// 去掉转写结果里的「嗯」「呃」「um」「uh」等语气词
    #[serde(default = "default_true")]
    pub remove_filler_words: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VoiceMicrophone {
    pub device_id: String,
    #[serde(default)]
    pub label: String,
}

pub const VOICE_CUSTOM_WORDS_LIMIT: usize = 100;
/// 与 src-tauri voice_local/catalog.rs 的 LOCAL_MODELS 保持一致
pub const VOICE_LOCAL_MODELS: [&str; 2] = ["sense-voice", "qwen3-asr"];
pub const VOICE_CUSTOM_WORD_MAX_CHARS: usize = 50;

impl VoiceSettings {
    pub fn merge_missing_defaults(&mut self) {
        if !matches!(
            self.provider.as_str(),
            "dashscope" | "mimo" | "custom" | "local"
        ) {
            self.provider = default_voice_provider();
        }
        if !matches!(self.region.as_str(), "cn" | "intl") {
            self.region = default_voice_region();
        }
        if self.model.trim().is_empty() {
            self.model = default_voice_model();
        }
        if self.mimo_base_url.trim().is_empty() {
            self.mimo_base_url = default_voice_mimo_base_url();
        } else {
            self.mimo_base_url = self.mimo_base_url.trim().trim_end_matches('/').to_string();
        }
        if self.mimo_model.trim().is_empty() {
            self.mimo_model = default_voice_mimo_model();
        }
        if self.custom_base_url.trim().is_empty() {
            self.custom_base_url = default_voice_custom_base_url();
        } else {
            self.custom_base_url = self
                .custom_base_url
                .trim()
                .trim_end_matches('/')
                .to_string();
        }
        if self.custom_model.trim().is_empty() {
            self.custom_model = default_voice_custom_model();
        }
        if !VOICE_LOCAL_MODELS.contains(&self.local_model.as_str()) {
            self.local_model = default_voice_local_model();
        }
        if let Some(language) = self.language.as_ref() {
            if language.trim().is_empty() {
                self.language = None;
            }
        }
        if !(1..=300).contains(&self.max_record_seconds) {
            self.max_record_seconds = default_voice_max_record_seconds();
        }
        let mut seen_words = std::collections::HashSet::new();
        self.custom_words = std::mem::take(&mut self.custom_words)
            .into_iter()
            .map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|word| {
                !word.is_empty()
                    && word.chars().count() <= VOICE_CUSTOM_WORD_MAX_CHARS
                    && seen_words.insert(word.to_lowercase())
            })
            .take(VOICE_CUSTOM_WORDS_LIMIT)
            .collect();
        let mut seen_mics = std::collections::HashSet::new();
        self.microphones.retain(|mic| {
            !mic.device_id.trim().is_empty() && seen_mics.insert(mic.device_id.clone())
        });
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CCChanSettings {
    /// 没有 Bot（或 Bot 没选形象）时用的角色。
    #[serde(default = "default_ccchan_pet_id")]
    pub default_pet_id: String,
    // 宠物模块默认不打开：开机自动显示与浮窗可见均默认 false（bool 的 serde
    // 默认即 false）。老用户已持久化的设置不受影响，仅全新安装默认隐藏。
    #[serde(default)]
    pub auto_start: bool,
    #[serde(default)]
    pub window_visible: bool,
    #[serde(default)]
    pub window_x: Option<f64>,
    #[serde(default)]
    pub window_y: Option<f64>,
    /// window_x/y 是否为物理像素。旧版本存的是逻辑像素（缺字段 = false），
    /// 首次恢复时按主显示器 scale 换算，之后统一以物理像素落盘。
    #[serde(default)]
    pub window_pos_physical: bool,
    #[serde(default = "default_ccchan_pet_size")]
    pub pet_size: f64,
    /// 桌宠当前代表的 Bot；None / 已删除 = 回退到第一个 Bot，没有 Bot 时用 cc酱。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_bot_id: Option<String>,
    /// 外观：桌宠 / 任务球（缺字段 = 桌宠，旧配置兼容）。
    #[serde(default)]
    pub appearance: CCChanAppearance,
    /// 任务球列表排序：最近输入优先 / 需要我优先。
    #[serde(default)]
    pub orb_sort: CCChanOrbSort,
    /// 任务球列表「悬停即切换」。
    #[serde(default = "default_true")]
    pub orb_hover_switch: bool,
}

/// ccchan 窗口外观。窗口尺寸随外观变化（见 src-tauri ccchan_window.rs）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CCChanAppearance {
    #[default]
    Pet,
    Orb,
}

/// 任务球列表排序。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CCChanOrbSort {
    /// 最近一次键盘输入越近越前。
    #[default]
    Recent,
    /// 状态权重优先（等你回复 › 出错 › …）。
    Attention,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLauncherSettings {
    #[serde(default)]
    pub overrides: HashMap<String, CliLauncherOverride>,
}

impl CliLauncherSettings {
    pub fn command_for(&self, cli_tool_id: &str) -> Option<&str> {
        self.overrides
            .get(cli_tool_id)
            .and_then(|override_value| override_value.command())
    }

    pub fn merge_missing_defaults(&mut self) {
        self.overrides = self
            .overrides
            .drain()
            .filter_map(|(cli_tool_id, mut override_value)| {
                let cli_tool_id = cli_tool_id.trim().to_string();
                if cli_tool_id.is_empty() {
                    return None;
                }
                override_value.command = override_value.command.trim().to_string();
                if override_value.command.is_empty() {
                    None
                } else {
                    Some((cli_tool_id, override_value))
                }
            })
            .collect();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliLauncherOverride {
    #[serde(default)]
    pub command: String,
}

impl CliLauncherOverride {
    pub fn command(&self) -> Option<&str> {
        let command = self.command.trim();
        (!command.is_empty()).then_some(command)
    }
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAccessSettings {
    /// 桌面端启动时是否自动启动 Web UI 服务。
    #[serde(default = "default_web_access_enabled")]
    pub enabled: bool,
    /// 启动 Web UI 服务后是否自动打开浏览器。
    #[serde(default)]
    pub auto_open: bool,
    #[serde(default = "default_web_access_port")]
    pub port: u16,
    /// 是否允许局域网访问。关闭时只监听 127.0.0.1。
    #[serde(default)]
    pub allow_lan: bool,
    /// 精确 IP 白名单；为空表示允许同网段客户端访问。
    #[serde(default)]
    pub ip_whitelist: Vec<String>,
    /// 启用账号密码登录。若未配置密码，运行时会降级为仅本机访问。
    #[serde(default)]
    pub auth_enabled: bool,
    #[serde(default = "default_web_access_username")]
    pub username: String,
    #[serde(default)]
    pub password_salt: Option<String>,
    #[serde(default)]
    pub password_hash: Option<String>,
    /// Web 端空闲自动锁屏分钟数；0 表示不自动锁屏。
    #[serde(default = "default_web_lock_on_idle_minutes")]
    pub lock_on_idle_minutes: u16,
    /// 远程只读模式：非回环来源（含 Tailscale Serve 等本机反向代理转发的远程流量）
    /// 的已登录会话仅允许只读操作；回环来源（本机浏览器）始终全权。
    #[serde(default)]
    pub remote_read_only: bool,
    /// 远程只读模式的例外：已通过密码鉴权的远程会话允许写入。
    /// 仅在 remote_read_only 开启且 auth_required() 为真时生效——
    /// 未配置密码时该开关不放行任何写入（fail-safe）。
    #[serde(default)]
    pub remote_authenticated_write: bool,
    /// 允许其他 CC-Panes 设备用设备令牌连接本机（docs/111）。开启后 Web 服务监听所有网卡；
    /// 浏览器访问仍受 allow_lan + 密码约束，未带令牌的局域网请求一律拒绝。
    #[serde(default)]
    pub allow_devices: bool,
}

impl WebAccessSettings {
    pub fn merge_missing_defaults(&mut self) {
        if !(1..=65535).contains(&self.port) {
            self.port = default_web_access_port();
        }
        if self.username.trim().is_empty() {
            self.username = default_web_access_username();
        } else {
            self.username = self.username.trim().to_string();
        }
        self.ip_whitelist = self
            .ip_whitelist
            .iter()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        if self.lock_on_idle_minutes > 24 * 60 {
            self.lock_on_idle_minutes = default_web_lock_on_idle_minutes();
        }
        if self.password_hash.as_deref().is_some_and(str::is_empty) {
            self.password_hash = None;
        }
        if self.password_salt.as_deref().is_some_and(str::is_empty) {
            self.password_salt = None;
        }
    }

    pub fn password_configured(&self) -> bool {
        self.password_hash.is_some() && self.password_salt.is_some()
    }

    pub fn auth_required(&self) -> bool {
        self.auth_enabled && self.password_configured()
    }

    pub fn set_password(&mut self, password: &str) -> anyhow::Result<()> {
        let trimmed = password.trim();
        if trimmed.is_empty() {
            self.password_salt = None;
            self.password_hash = None;
            return Ok(());
        }
        let salt = generate_salt_hex();
        let hash = hash_web_password(trimmed, &salt)?;
        self.password_salt = Some(salt);
        self.password_hash = Some(hash);
        Ok(())
    }

    pub fn verify_password(&self, password: &str) -> bool {
        let Some(salt) = self.password_salt.as_deref() else {
            return false;
        };
        let Some(expected) = self.password_hash.as_deref() else {
            return false;
        };
        let Ok(actual) = hash_web_password(password, salt) else {
            return false;
        };
        constant_time_eq(actual.as_bytes(), expected.as_bytes())
    }
}

pub const CCCHAN_PET_SIZE_MIN: f64 = 80.0;
pub const CCCHAN_PET_SIZE_MAX: f64 = 240.0;

impl CCChanSettings {
    pub fn merge_missing_defaults(&mut self) {
        if self.default_pet_id.trim().is_empty() {
            self.default_pet_id = default_ccchan_pet_id();
        }
        if !self.pet_size.is_finite()
            || !(CCCHAN_PET_SIZE_MIN..=CCCHAN_PET_SIZE_MAX).contains(&self.pet_size)
        {
            self.pet_size = default_ccchan_pet_size();
        }
        self.active_bot_id = self
            .active_bot_id
            .take()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
    }
}

fn default_ccchan_pet_id() -> String {
    // 与前端 useCCChanStore 的 DEFAULT_CCCHAN_SETTINGS / FALLBACK_PET 保持一致。
    "homie".to_string()
}

fn default_ccchan_pet_size() -> f64 {
    120.0
}

fn default_true() -> bool {
    true
}

fn default_tray_max_pending_entries() -> u8 {
    5
}

fn deserialize_bool_default_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(true))
}

fn default_voice_provider() -> String {
    "dashscope".to_string()
}

fn default_voice_region() -> String {
    "cn".to_string()
}

fn default_voice_model() -> String {
    "qwen3-asr-flash".to_string()
}

fn default_voice_mimo_base_url() -> String {
    "https://api.xiaomimimo.com/v1".to_string()
}

fn default_voice_mimo_model() -> String {
    "mimo-v2.5".to_string()
}

fn default_voice_custom_base_url() -> String {
    "http://127.0.0.1:8080/v1".to_string()
}

fn default_voice_custom_model() -> String {
    "whisper-1".to_string()
}

fn default_voice_local_model() -> String {
    VOICE_LOCAL_MODELS[0].to_string()
}

fn default_voice_max_record_seconds() -> u32 {
    60
}

fn default_web_access_enabled() -> bool {
    true
}

fn default_web_access_port() -> u16 {
    DEFAULT_WEB_ACCESS_PORT
}

fn default_web_access_username() -> String {
    "admin".to_string()
}

fn default_web_lock_on_idle_minutes() -> u16 {
    30
}

fn generate_salt_hex() -> String {
    use rand::{rngs::OsRng, RngCore};

    let mut bytes = [0_u8; 16];
    OsRng.fill_bytes(&mut bytes);
    bytes_to_hex(&bytes)
}

fn hash_web_password(password: &str, salt_hex: &str) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};

    let salt = hex_to_bytes(salt_hex)?;
    let mut digest = Vec::with_capacity(password.len() + salt.len());
    digest.extend_from_slice(password.as_bytes());
    digest.extend_from_slice(&salt);

    for _ in 0..WEB_PASSWORD_HASH_ITERATIONS {
        let mut hasher = Sha256::new();
        hasher.update(&digest);
        hasher.update(&salt);
        digest = hasher.finalize().to_vec();
    }

    Ok(format!(
        "sha256:{}:{}",
        WEB_PASSWORD_HASH_ITERATIONS,
        bytes_to_hex(&digest)
    ))
}

fn hex_to_bytes(value: &str) -> anyhow::Result<Vec<u8>> {
    let value = value.trim();
    if !value.len().is_multiple_of(2) {
        anyhow::bail!("invalid hex length");
    }
    let mut bytes = Vec::with_capacity(value.len() / 2);
    for chunk in value.as_bytes().chunks(2) {
        let hex = std::str::from_utf8(chunk)?;
        bytes.push(u8::from_str_radix(hex, 16)?);
    }
    Ok(bytes)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let diff = left
        .iter()
        .zip(right.iter())
        .fold(0_u8, |acc, (left, right)| acc | (left ^ right));
    diff == 0
}

// ---- 默认值实现 ----

impl Default for ProxySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            proxy_type: "http".to_string(),
            host: String::new(),
            port: 7890,
            username: None,
            password: None,
            no_proxy: Some("localhost,127.0.0.1".to_string()),
        }
    }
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

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_TERMINAL_FONT_SIZE,
            font_family: "\"Maple Mono NF CN\", \"Maple Mono\", \"Cascadia Code\", \"Cascadia Mono\", \"JetBrains Mono\", Consolas, \"Sarasa Mono SC\", \"Microsoft YaHei UI\", \"PingFang SC\", monospace".to_string(),
            cursor_style: "block".to_string(),
            cursor_blink: false,
            cursor_color: None,
            cursor_accent: None,
            selection_background: None,
            selection_foreground: None,
            auto_close_completed_tasks: false,
            scrollback: crate::constants::terminal::DEFAULT_SCROLLBACK,
            theme_mode: default_terminal_theme_mode(),
            renderer_mode: default_terminal_renderer_mode(),
            cli_buffer_modes: None,
            show_context_usage: true,
            auto_trust_registered_projects: false,
            show_status_bar: true,
            task_queue_enabled: true,
            path_links_enabled: true,
            shell: None,
            disable_conpty_sanitize: None,
            resume_id_backfill_enabled: None,
            daemon_enabled: true,
            daemon_orphan_ttl_minutes: default_daemon_orphan_ttl_minutes(),
            daemon_orphan_reaper_disabled: false,
            snapshot_apply_kill_enabled: false,
            auto_adopt_daemon_sessions: true,
            lower_session_priority: true,
            keep_awake_while_working: true,
            session_cpu_weight: None,
            split_shortcut_passthrough: false,
            inline_images_enabled: false,
        }
    }
}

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

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            on_exit: true,
            on_waiting_input: true,
            only_when_unfocused: true,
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

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            provider: default_voice_provider(),
            enabled: false,
            dashscope_api_key: String::new(),
            region: default_voice_region(),
            model: default_voice_model(),
            mimo_api_key: String::new(),
            mimo_base_url: default_voice_mimo_base_url(),
            mimo_model: default_voice_mimo_model(),
            custom_api_key: String::new(),
            custom_base_url: default_voice_custom_base_url(),
            custom_model: default_voice_custom_model(),
            custom_prefer_wav: false,
            local_model: default_voice_local_model(),
            language: None,
            enable_itn: false,
            max_record_seconds: default_voice_max_record_seconds(),
            show_floating_button: true,
            microphones: Vec::new(),
            custom_words: Vec::new(),
            remove_filler_words: true,
        }
    }
}

impl Default for CCChanSettings {
    fn default() -> Self {
        Self {
            default_pet_id: default_ccchan_pet_id(),
            auto_start: false,
            window_visible: false,
            window_x: None,
            window_y: None,
            window_pos_physical: false,
            pet_size: default_ccchan_pet_size(),
            active_bot_id: None,
            appearance: CCChanAppearance::Pet,
            orb_sort: CCChanOrbSort::Recent,
            orb_hover_switch: true,
        }
    }
}

impl Default for WebAccessSettings {
    fn default() -> Self {
        Self {
            enabled: default_web_access_enabled(),
            auto_open: false,
            port: default_web_access_port(),
            allow_lan: false,
            ip_whitelist: Vec::new(),
            auth_enabled: false,
            username: default_web_access_username(),
            password_salt: None,
            password_hash: None,
            lock_on_idle_minutes: default_web_lock_on_idle_minutes(),
            remote_read_only: false,
            remote_authenticated_write: false,
            allow_devices: false,
        }
    }
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            close_to_tray: default_close_to_tray(),
            auto_start: false,
            language: "zh-CN".to_string(),
            data_dir: None,
            memory_db_path: None,
            search_scope: SearchScope::default(),
            log_level: default_log_level(),
            onboarding_completed: false,
            default_cli_tool: default_cli_tool(),
            launch_favorites: default_launch_favorites(),
            // 新装用户默认收起非常用启动项（只见收藏的几条）。字段上的
            // #[serde(default)] 保持 false：老 config.toml 缺该键时行为不变。
            hide_non_favorite_launch_actions: true,
            disable_wsl_usage_scan: false,
            show_system_resources: true,
            tray_show_session_status: true,
            tray_max_pending_entries: default_tray_max_pending_entries(),
            tray_tooltip_summary: true,
            tray_confirm_quit: true,
        }
    }
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            notify_enabled: true,
            skipped_version: None,
            last_notified_at: None,
        }
    }
}

impl Default for TipsSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            last_shown_at: None,
            seen: Vec::new(),
            tried: Vec::new(),
            dismiss_run: 0,
            session_count: 0,
        }
    }
}

impl ProxySettings {
    /// 将代理配置转换为环境变量
    pub fn to_env_vars(&self) -> HashMap<String, String> {
        let mut vars = HashMap::new();
        if !self.enabled || self.host.is_empty() {
            return vars;
        }

        let auth = match (&self.username, &self.password) {
            (Some(user), Some(pass)) if !user.is_empty() => {
                format!(
                    "{}:{}@",
                    urlencoding::encode(user),
                    urlencoding::encode(pass)
                )
            }
            _ => String::new(),
        };

        let proxy_url = format!("{}://{}{}:{}", self.proxy_type, auth, self.host, self.port);

        vars.insert("HTTP_PROXY".to_string(), proxy_url.clone());
        vars.insert("HTTPS_PROXY".to_string(), proxy_url.clone());
        vars.insert("http_proxy".to_string(), proxy_url.clone());
        vars.insert("https_proxy".to_string(), proxy_url.clone());
        vars.insert("ALL_PROXY".to_string(), proxy_url);

        if let Some(ref no_proxy) = self.no_proxy {
            if !no_proxy.is_empty() {
                vars.insert("NO_PROXY".to_string(), no_proxy.clone());
                vars.insert("no_proxy".to_string(), no_proxy.clone());
            }
        }

        vars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 隐私开关全部默认关闭，Dev 构建也一样；老配置没有这一节时读进来也是关的。
    #[test]
    fn privacy_switches_default_off_in_every_build() {
        let defaults = AppSettings::default().privacy;
        assert!(!defaults.channel_purity);
        assert!(!defaults.disable_telemetry);
        assert!(!defaults.hide_accounts);
        assert!(!defaults.redact_gateway);
        let missing_section: AppSettings = toml::from_str("").expect("empty config parses");
        assert_eq!(missing_section.privacy, PrivacySettings::default());
        let enabled: AppSettings =
            toml::from_str("[privacy]\nchannelPurity = true\n").expect("privacy parses");
        assert!(enabled.privacy.channel_purity);
        assert!(!enabled.privacy.disable_telemetry);
        let both: AppSettings =
            toml::from_str("[privacy]\ndisableTelemetry = true\nhideAccounts = true\n")
                .expect("privacy parses");
        assert!(both.privacy.disable_telemetry);
        assert!(both.privacy.hide_accounts);
        assert!(!enabled.privacy.redact_gateway, "missing key stays off");
        let gateway: AppSettings =
            toml::from_str("[privacy]\nredactGateway = true\n").expect("privacy parses");
        assert!(gateway.privacy.redact_gateway);
    }

    /// 实验功能默认值跟随 Dev/Release 隔离：debug 全开、release 全关；老配置缺
    /// 整节或缺单键时都按此回落（字段级 default 与结构体 Default 同口径）。
    #[test]
    fn experimental_defaults_follow_debug_assertions() {
        let expected = cfg!(debug_assertions);
        let defaults = ExperimentalSettings::default();
        assert_eq!(defaults.drama_studio, expected);
        assert_eq!(defaults.skill_market, expected);

        let missing_section: AppSettings = toml::from_str("").expect("empty config parses");
        assert_eq!(missing_section.experimental.drama_studio, expected);

        let partial: AppSettings =
            toml::from_str("[experimental]\nskillMarket = false\n").expect("partial parses");
        assert!(!partial.experimental.skill_market);
        assert_eq!(partial.experimental.drama_studio, expected);
    }

    #[test]
    fn theme_shape_defaults_for_legacy_config() {
        let settings: ThemeSettings =
            toml::from_str("mode = \"deep-ink\"").expect("parse legacy theme settings");

        assert_eq!(settings.shape, "soft");
    }

    #[test]
    fn theme_shape_preserves_all_supported_values() {
        for shape in ["soft", "slab", "sharp", "glass", "panel", "carbon"] {
            let mut settings: ThemeSettings =
                toml::from_str(&format!("mode = \"deep-ink\"\nshape = \"{shape}\""))
                    .expect("parse supported theme shape");

            settings.merge_missing_defaults();
            assert_eq!(settings.shape, shape);
        }
    }

    #[test]
    fn theme_shape_normalizes_invalid_persisted_values() {
        let mut settings: ThemeSettings =
            toml::from_str("mode = \"deep-ink\"\nshape = \"glass; color: red\"")
                .expect("parse untrusted theme shape");

        settings.merge_missing_defaults();
        assert_eq!(settings.shape, "soft");
    }

    #[test]
    fn terminal_settings_without_orphan_ttl_defaults_to_24h() {
        // 老 config.toml 无该键时不报错，回落到默认 24h；禁用开关默认关闭。
        let toml_str = r#"
            fontSize = 15
            fontFamily = "monospace"
            cursorStyle = "block"
            cursorBlink = false
            scrollback = 20000
        "#;
        let settings: TerminalSettings = toml::from_str(toml_str).expect("parse legacy config");
        assert_eq!(
            settings.daemon_orphan_ttl_minutes,
            DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
        );
        assert!(!settings.daemon_orphan_reaper_disabled);
        assert!(settings.show_context_usage);
    }

    #[test]
    fn terminal_settings_enable_auto_adoption_by_default() {
        assert!(TerminalSettings::default().auto_adopt_daemon_sessions);
        assert!(TerminalSettings::default().show_context_usage);
        assert!(!TerminalSettings::default().auto_trust_registered_projects);
        assert!(TerminalSettings::default().show_status_bar);
        assert!(TerminalSettings::default().path_links_enabled);
    }

    #[test]
    fn terminal_settings_without_show_status_bar_defaults_to_true() {
        // 老 config.toml 不含 showStatusBar：回落 true，不能整段失败。
        let toml_str = r#"
            fontSize = 15
            fontFamily = "monospace"
            cursorStyle = "block"
            cursorBlink = false
            scrollback = 20000
        "#;
        let settings: TerminalSettings = toml::from_str(toml_str).expect("parse legacy config");
        assert!(settings.show_status_bar);
    }

    #[test]
    fn terminal_settings_without_task_queue_enabled_defaults_to_true() {
        let settings: TerminalSettings = toml::from_str(
            r#"
            fontSize = 15
            fontFamily = "monospace"
            cursorStyle = "block"
            cursorBlink = false
            scrollback = 20000
        "#,
        )
        .expect("parse legacy terminal settings");

        assert!(settings.task_queue_enabled);
    }

    #[test]
    fn terminal_settings_task_queue_false_round_trips() {
        let settings = TerminalSettings {
            task_queue_enabled: false,
            ..Default::default()
        };

        let encoded = toml::to_string(&settings).expect("serialize terminal settings");
        let decoded: TerminalSettings = toml::from_str(&encoded).expect("deserialize settings");

        assert!(!decoded.task_queue_enabled);
    }

    #[test]
    fn invalid_task_queue_enabled_only_normalizes_that_field() {
        let settings: TerminalSettings = toml::from_str(
            r#"
            fontSize = 17
            fontFamily = "preserved"
            cursorStyle = "bar"
            cursorBlink = true
            scrollback = 32100
            taskQueueEnabled = "yes"
        "#,
        )
        .expect("invalid queue toggle should not reject terminal settings");

        assert!(settings.task_queue_enabled);
        assert_eq!(settings.font_size, 17);
        assert_eq!(settings.font_family, "preserved");
        assert_eq!(settings.cursor_style, "bar");
        assert!(settings.cursor_blink);
        assert_eq!(settings.scrollback, 32100);
    }

    #[test]
    fn terminal_settings_without_path_links_enabled_defaults_to_true() {
        let toml_str = r#"
            fontSize = 15
            fontFamily = "monospace"
            cursorStyle = "block"
            cursorBlink = false
            scrollback = 20000
        "#;
        let settings: TerminalSettings = toml::from_str(toml_str).expect("parse legacy config");
        assert!(settings.path_links_enabled);
    }

    #[test]
    fn terminal_settings_without_inline_images_enabled_defaults_to_false() {
        let toml_str = r#"
            fontSize = 15
            fontFamily = "monospace"
            cursorStyle = "block"
            cursorBlink = false
            scrollback = 20000
        "#;
        let settings: TerminalSettings = toml::from_str(toml_str).expect("parse legacy config");
        assert!(!settings.inline_images_enabled);
        assert!(!TerminalSettings::default().inline_images_enabled);
    }

    #[test]
    fn orchestrator_settings_without_mcp_yolo_permission_defaults_to_false() {
        let settings: OrchestratorSettings =
            toml::from_str("bindMode = \"auto\"").expect("parse legacy orchestrator settings");

        assert!(!settings.allow_mcp_yolo_profiles);
        assert!(!OrchestratorSettings::default().allow_mcp_yolo_profiles);
    }

    /// 老 config.toml 没有 `[performance]` 节：整节回落默认；有节但越界：经 AppSettings
    /// 的 merge 链钳位（而非丢弃）。
    #[test]
    fn app_settings_without_performance_section_loads_and_clamps() {
        let legacy: AppSettings =
            toml::from_str("[experimental]\nskillMarket = false\n").expect("legacy config parses");
        assert_eq!(legacy.performance, PerformanceSettings::default());

        let mut out_of_range: AppSettings =
            toml::from_str("[performance]\nparkedTerminalLimit = 99\nheavyGateTimeoutSecs = 1\n")
                .expect("parses");
        out_of_range.merge_missing_defaults();
        assert_eq!(out_of_range.performance.parked_terminal_limit, 12);
        assert_eq!(out_of_range.performance.heavy_gate_timeout_secs, 10);
    }

    #[test]
    fn merge_missing_defaults_clamps_orphan_ttl_to_seven_days() {
        let mut settings = TerminalSettings {
            daemon_orphan_ttl_minutes: MAX_DAEMON_ORPHAN_TTL_MINUTES + 1,
            ..TerminalSettings::default()
        };
        settings.merge_missing_defaults();
        assert_eq!(
            settings.daemon_orphan_ttl_minutes,
            MAX_DAEMON_ORPHAN_TTL_MINUTES
        );
    }

    #[test]
    fn merge_missing_defaults_migrates_legacy_zero_ttl_to_default() {
        // 旧默认 0 =“永不过期”已废弃：无法区分显式 0 与旧默认落盘的 0，
        // 一律升为默认 TTL；永不回收由 daemon_orphan_reaper_disabled 表达。
        let mut zero = TerminalSettings {
            daemon_orphan_ttl_minutes: 0,
            ..TerminalSettings::default()
        };
        zero.merge_missing_defaults();
        assert_eq!(
            zero.daemon_orphan_ttl_minutes,
            DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
        );
    }

    #[test]
    fn merge_missing_defaults_preserves_reaper_disabled_flag() {
        let mut settings = TerminalSettings {
            daemon_orphan_reaper_disabled: true,
            daemon_orphan_ttl_minutes: 0,
            ..TerminalSettings::default()
        };
        settings.merge_missing_defaults();
        // 禁用开关保留；TTL 仍被迁移但不影响禁用语义（reaper 先查开关）
        assert!(settings.daemon_orphan_reaper_disabled);
        assert_eq!(
            settings.daemon_orphan_ttl_minutes,
            DEFAULT_DAEMON_ORPHAN_TTL_MINUTES
        );
    }

    #[test]
    fn shortcut_defaults_include_pane_focus_bindings() {
        let bindings = ShortcutSettings::default().bindings;

        assert_eq!(
            bindings.get("focus-pane-left"),
            Some(&"Alt+Left".to_string())
        );
        assert_eq!(
            bindings.get("focus-pane-right"),
            Some(&"Alt+Right".to_string())
        );
        assert_eq!(bindings.get("focus-pane-up"), Some(&"Alt+Up".to_string()));
        assert_eq!(
            bindings.get("focus-pane-down"),
            Some(&"Alt+Down".to_string())
        );
        assert_eq!(bindings.get("voice-input"), Some(&"Ctrl+Alt+M".to_string()));
        assert_eq!(
            bindings.get("toggle-layouts"),
            Some(&"Ctrl+Alt+L".to_string())
        );
        assert_eq!(bindings.get("switch-layout-1"), Some(&"Alt+1".to_string()));
        assert_eq!(bindings.get("switch-layout-9"), Some(&"Alt+9".to_string()));
        assert_eq!(
            bindings.get("terminal-zoom-in"),
            Some(&"Ctrl+=".to_string())
        );
        assert_eq!(
            bindings.get("terminal-zoom-out"),
            Some(&"Ctrl+-".to_string())
        );
        assert_eq!(
            bindings.get("terminal-zoom-reset"),
            Some(&"Ctrl+0".to_string())
        );
    }

    #[test]
    fn merge_missing_defaults_adds_switch_layout_bindings_for_legacy_settings() {
        let mut settings = ShortcutSettings {
            bindings: HashMap::from([("toggle-sidebar".to_string(), "Ctrl+B".to_string())]),
        };

        settings.merge_missing_defaults();

        assert_eq!(
            settings.bindings.get("switch-layout-3"),
            Some(&"Alt+3".to_string())
        );
    }

    #[test]
    fn merge_missing_defaults_removes_retired_mini_mode_binding() {
        assert!(!ShortcutSettings::default()
            .bindings
            .contains_key("toggle-mini-mode"));

        let mut settings = ShortcutSettings {
            bindings: HashMap::from([
                ("toggle-sidebar".to_string(), "Ctrl+B".to_string()),
                ("toggle-mini-mode".to_string(), "Ctrl+M".to_string()),
            ]),
        };

        settings.merge_missing_defaults();

        assert!(!settings.bindings.contains_key("toggle-mini-mode"));
        assert_eq!(
            settings.bindings.get("toggle-sidebar"),
            Some(&"Ctrl+B".to_string())
        );
    }

    #[test]
    fn merge_missing_defaults_preserves_existing_overrides() {
        let mut settings = ShortcutSettings {
            bindings: HashMap::from([("focus-pane-left".to_string(), "Ctrl+Alt+Left".to_string())]),
        };

        settings.merge_missing_defaults();

        assert_eq!(
            settings.bindings.get("focus-pane-left"),
            Some(&"Ctrl+Alt+Left".to_string())
        );
        assert_eq!(
            settings.bindings.get("focus-pane-right"),
            Some(&"Alt+Right".to_string())
        );
    }

    #[test]
    fn merge_missing_defaults_does_not_create_binding_conflicts() {
        let mut settings = ShortcutSettings {
            bindings: HashMap::from([("custom-action".to_string(), "Alt+Left".to_string())]),
        };

        settings.merge_missing_defaults();

        assert_eq!(
            settings.bindings.get("custom-action"),
            Some(&"Alt+Left".to_string())
        );
        assert!(!settings.bindings.contains_key("focus-pane-left"));
        assert_eq!(
            settings.bindings.get("focus-pane-right"),
            Some(&"Alt+Right".to_string())
        );
    }

    #[test]
    fn merge_missing_defaults_allows_context_disjoint_ctrl_minus_bindings() {
        let mut settings = ShortcutSettings {
            bindings: HashMap::from([("split-down".to_string(), "Ctrl+-".to_string())]),
        };

        settings.merge_missing_defaults();

        assert_eq!(
            settings.bindings.get("split-down"),
            Some(&"Ctrl+-".to_string())
        );
        assert_eq!(
            settings.bindings.get("terminal-zoom-out"),
            Some(&"Ctrl+-".to_string())
        );
    }

    #[test]
    fn terminal_merge_missing_defaults_preserves_legacy_scrollback() {
        let mut settings = TerminalSettings {
            scrollback: crate::constants::terminal::LEGACY_DEFAULT_SCROLLBACK,
            ..Default::default()
        };

        settings.merge_missing_defaults();

        assert_eq!(
            settings.scrollback,
            crate::constants::terminal::LEGACY_DEFAULT_SCROLLBACK
        );
    }

    #[test]
    fn terminal_merge_missing_defaults_preserves_custom_scrollback() {
        let mut settings = TerminalSettings {
            scrollback: 5_000,
            ..Default::default()
        };

        settings.merge_missing_defaults();

        assert_eq!(settings.scrollback, 5_000);
    }

    #[test]
    fn terminal_merge_missing_defaults_preserves_previous_default_scrollback() {
        let mut settings = TerminalSettings {
            scrollback: crate::constants::terminal::PREVIOUS_DEFAULT_SCROLLBACK,
            ..Default::default()
        };

        settings.merge_missing_defaults();

        assert_eq!(
            settings.scrollback,
            crate::constants::terminal::PREVIOUS_DEFAULT_SCROLLBACK
        );
    }

    /// 旧 config.toml 里没有这两个键，反序列化必须补默认而不是整段失败。
    #[test]
    fn terminal_settings_deserialize_without_resource_keys() {
        let settings: TerminalSettings =
            toml::from_str("fontSize = 14\nfontFamily = \"Consolas\"\ncursorStyle = \"block\"\ncursorBlink = false\nscrollback = 20000\n")
                .expect("legacy config without resource policy keys must still parse");

        assert!(settings.lower_session_priority, "默认应降优先级");
        assert_eq!(settings.session_cpu_weight, None);
    }

    #[test]
    fn keep_awake_defaults_on_for_legacy_config() {
        let settings: TerminalSettings = toml::from_str("fontSize = 14\nfontFamily = \"Consolas\"\ncursorStyle = \"block\"\ncursorBlink = false\nscrollback = 20000\n")
            .expect("legacy config without keepAwakeWhileWorking must still parse");
        assert!(settings.keep_awake_while_working);
        assert!(TerminalSettings::default().keep_awake_while_working);
    }

    #[test]
    fn terminal_settings_clamp_out_of_range_cpu_weight() {
        // 手改过 config.toml 的用户写了越界值，不该因此丢掉整项设置。
        let mut settings = TerminalSettings {
            session_cpu_weight: Some(200),
            ..TerminalSettings::default()
        };
        settings.merge_missing_defaults();
        assert_eq!(
            settings.session_cpu_weight,
            Some(crate::models::resource_policy::CPU_WEIGHT_MAX)
        );
    }

    #[test]
    fn terminal_settings_resource_policy_reflects_toggle() {
        let mut settings = TerminalSettings::default();
        assert!(settings.resource_policy().lower_priority);

        settings.lower_session_priority = false;
        let policy = settings.resource_policy();
        assert!(!policy.lower_priority);
        assert!(policy.is_noop(), "关掉开关后应完全不干预");
    }

    #[test]
    fn terminal_merge_missing_defaults_resets_invalid_renderer_mode() {
        let mut settings = TerminalSettings {
            renderer_mode: "unknown".to_string(),
            ..Default::default()
        };

        settings.merge_missing_defaults();

        assert_eq!(settings.renderer_mode, "auto");
    }

    #[test]
    fn terminal_merge_missing_defaults_sanitizes_cli_buffer_modes() {
        let mut settings = TerminalSettings::default();
        let mut modes = std::collections::HashMap::new();
        modes.insert("claude".to_string(), "native".to_string());
        modes.insert("codex".to_string(), "bogus".to_string());
        settings.cli_buffer_modes = Some(modes);

        settings.merge_missing_defaults();

        let kept = settings
            .cli_buffer_modes
            .expect("valid entries should survive");
        assert_eq!(kept.get("claude").map(String::as_str), Some("native"));
        assert!(
            !kept.contains_key("codex"),
            "invalid value should be dropped"
        );

        // 全部无效 → 退化为 None，不给 config.toml 留空表。
        let mut settings = TerminalSettings::default();
        let mut modes = std::collections::HashMap::new();
        modes.insert("codex".to_string(), "bogus".to_string());
        settings.cli_buffer_modes = Some(modes);
        settings.merge_missing_defaults();
        assert!(settings.cli_buffer_modes.is_none());
    }

    #[test]
    fn terminal_merge_missing_defaults_normalizes_appearance_values() {
        let mut settings = TerminalSettings {
            font_size: 5,
            theme_mode: "unknown".to_string(),
            ..Default::default()
        };

        settings.merge_missing_defaults();

        assert_eq!(settings.font_size, DEFAULT_TERMINAL_FONT_SIZE);
        assert_eq!(settings.theme_mode, "followApp");
    }

    #[test]
    fn ccchan_merge_missing_defaults_normalizes_pet_size_and_pet_id() {
        let mut settings = CCChanSettings::default();
        assert!(settings.active_bot_id.is_none());
        assert_eq!(settings.pet_size, 120.0);
        assert_eq!(settings.default_pet_id, "homie");

        settings.pet_size = 10.0;
        settings.default_pet_id = "  ".to_string();
        settings.merge_missing_defaults();
        assert_eq!(settings.pet_size, 120.0);
        assert_eq!(settings.default_pet_id, "homie");

        settings.pet_size = f64::NAN;
        settings.merge_missing_defaults();
        assert_eq!(settings.pet_size, 120.0);

        settings.pet_size = 240.0;
        settings.merge_missing_defaults();
        assert_eq!(settings.pet_size, 240.0);
    }

    #[test]
    fn ccchan_settings_deserializes_legacy_config_without_new_fields() {
        // 旧配置里已删除的字段（aiEngine / soundEnabled / wanderEnabled）必须被忽略，
        // 而不是让整份设置反序列化失败。
        let settings: CCChanSettings = serde_json::from_str(
            r#"{"aiEngine":"codex","soundEnabled":false,"wanderEnabled":true,"defaultPetId":"doro.codex-pet","windowX":10.0,"windowY":20.0}"#,
        )
        .expect("legacy ccchan settings");
        assert_eq!(settings.pet_size, 120.0);
        assert_eq!(settings.default_pet_id, "doro.codex-pet");
        assert!(!settings.window_pos_physical);
        assert!(settings.active_bot_id.is_none());
        assert_eq!(settings.appearance, CCChanAppearance::Pet);
        assert_eq!(settings.orb_sort, CCChanOrbSort::Recent);
        assert!(settings.orb_hover_switch);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["appearance"], "pet");
        assert_eq!(json["orbSort"], "recent");
        assert!(json.get("aiEngine").is_none());
        assert!(json.get("wanderEnabled").is_none());
        let toml_settings: CCChanSettings =
            toml::from_str("aiEngine = \"claude\"\nsoundEnabled = true\nactiveBotId = \" b1 \"\n")
                .expect("legacy toml ccchan settings");
        let mut toml_settings = toml_settings;
        toml_settings.merge_missing_defaults();
        assert_eq!(toml_settings.active_bot_id.as_deref(), Some("b1"));
    }

    #[test]
    fn ccchan_settings_round_trips_orb_appearance() {
        let settings: CCChanSettings = serde_json::from_str(
            r#"{"appearance":"orb","orbSort":"attention","orbHoverSwitch":false}"#,
        )
        .expect("orb ccchan settings");
        assert_eq!(settings.appearance, CCChanAppearance::Orb);
        assert_eq!(settings.orb_sort, CCChanOrbSort::Attention);
        assert!(!settings.orb_hover_switch);
        let toml_text = toml::to_string(&settings).expect("serialize toml");
        let back: CCChanSettings = toml::from_str(&toml_text).expect("toml round trip");
        assert_eq!(back.appearance, CCChanAppearance::Orb);
    }

    #[test]
    fn voice_settings_deserializes_legacy_config_without_new_fields() {
        let settings: VoiceSettings =
            serde_json::from_str(r#"{"provider":"mimo","enabled":true}"#).expect("legacy voice");
        assert!(settings.microphones.is_empty());
        assert!(settings.custom_words.is_empty());
        assert!(settings.remove_filler_words);
    }

    #[test]
    fn voice_merge_missing_defaults_normalizes_invalid_values() {
        let mut settings = VoiceSettings {
            provider: "unknown".to_string(),
            enabled: true,
            dashscope_api_key: "sk-test".to_string(),
            region: "invalid".to_string(),
            model: String::new(),
            mimo_api_key: "mimo-test".to_string(),
            mimo_base_url: " https://api.xiaomimimo.com/v1/ ".to_string(),
            mimo_model: String::new(),
            custom_api_key: String::new(),
            custom_base_url: " http://127.0.0.1:9000/v1/ ".to_string(),
            custom_model: String::new(),
            custom_prefer_wav: false,
            local_model: "whisper".to_string(),
            language: Some(" ".to_string()),
            enable_itn: true,
            max_record_seconds: 999,
            show_floating_button: true,
            microphones: vec![
                VoiceMicrophone {
                    device_id: "mic-a".to_string(),
                    label: "A".to_string(),
                },
                VoiceMicrophone {
                    device_id: " ".to_string(),
                    label: String::new(),
                },
                VoiceMicrophone {
                    device_id: "mic-a".to_string(),
                    label: "dup".to_string(),
                },
            ],
            custom_words: vec![
                "  CC   Panes ".to_string(),
                "cc panes".to_string(),
                String::new(),
                "x".repeat(VOICE_CUSTOM_WORD_MAX_CHARS + 1),
                "Tauri".to_string(),
            ],
            remove_filler_words: true,
        };

        settings.merge_missing_defaults();
        assert_eq!(
            settings.custom_words,
            vec!["CC Panes".to_string(), "Tauri".to_string()]
        );
        assert_eq!(settings.microphones.len(), 1);
        assert_eq!(settings.microphones[0].label, "A");

        assert_eq!(settings.provider, "dashscope");
        assert_eq!(settings.local_model, "sense-voice");
        assert_eq!(settings.region, "cn");
        assert_eq!(settings.model, "qwen3-asr-flash");
        assert_eq!(settings.mimo_base_url, "https://api.xiaomimimo.com/v1");
        assert_eq!(settings.mimo_model, "mimo-v2.5");
        assert_eq!(settings.custom_base_url, "http://127.0.0.1:9000/v1");
        assert_eq!(settings.custom_model, "whisper-1");
        assert_eq!(settings.language, None);
        assert_eq!(settings.max_record_seconds, 60);
    }

    #[test]
    fn voice_merge_keeps_custom_provider_and_backfills_legacy_config() {
        // 老配置没有 custom 字段：serde default 兜底 + merge 回填默认值
        let legacy: VoiceSettings =
            serde_json::from_str(r#"{"provider":"custom","dashscopeApiKey":"sk-keep"}"#).unwrap();
        let mut settings = legacy;
        settings.merge_missing_defaults();

        assert_eq!(settings.provider, "custom");
        assert_eq!(settings.dashscope_api_key, "sk-keep");
        assert_eq!(settings.custom_api_key, "");
        assert_eq!(settings.custom_base_url, "http://127.0.0.1:8080/v1");
        assert_eq!(settings.custom_model, "whisper-1");
        assert!(!settings.custom_prefer_wav);
    }

    #[test]
    fn app_settings_deserializes_cli_launchers_default_for_legacy_config() {
        let settings: AppSettings = toml::from_str("").unwrap();

        assert!(settings.cli_launchers.overrides.is_empty());
    }

    #[test]
    fn app_settings_deserializes_wallpaper_default_for_legacy_config() {
        // 老 config.toml 完全没有 [wallpaper]：整块回落默认，不能报错。
        let settings: AppSettings = toml::from_str("").unwrap();
        assert!(!settings.wallpaper.enabled);
        assert_eq!(settings.wallpaper.kind, "none");
        assert_eq!(settings.wallpaper.video.power_saver, "auto");
        assert_eq!(settings.wallpaper.music.volume, 0.5);
    }

    #[test]
    fn wallpaper_deserializes_partial_config_with_missing_nested_blocks() {
        // 只写了顶层字段、缺 video/music 子块：逐字段回落默认。
        let toml_str = r#"
            enabled = true
            kind = "image"
            file = "abc.png"
        "#;
        let settings: WallpaperSettings = toml::from_str(toml_str).expect("partial wallpaper");
        assert!(settings.enabled);
        assert_eq!(settings.file.as_deref(), Some("abc.png"));
        assert_eq!(settings.fit, "cover");
        assert!(settings.video.autoplay);
        assert!(settings.music.loop_playback);
    }

    #[test]
    fn legacy_config_without_music_pause_when_unfocused_deserializes_to_false() {
        // 老用户的 config.toml：[wallpaper.music] 存在但没有 pauseWhenUnfocused 字段。
        // 反序列化不能崩，且新字段落到 false（BGM 不随失焦暂停）。
        let toml_str = r#"
            [wallpaper]
            enabled = true
            kind = "image"
            file = "old.png"

            [wallpaper.video]
            autoplay = true
            playbackRate = 1.0
            pauseWhenUnfocused = true
            powerSaver = "auto"

            [wallpaper.music]
            enabled = true
            file = "bgm.mp3"
            volume = 0.4
            loopPlayback = true
            autoplay = true
        "#;
        let mut settings: AppSettings = toml::from_str(toml_str).expect("legacy config");
        settings.merge_missing_defaults();

        assert!(settings.wallpaper.music.enabled);
        assert_eq!(settings.wallpaper.music.volume, 0.4);
        assert!(settings.wallpaper.video.pause_when_unfocused);
        assert!(!settings.wallpaper.music.pause_when_unfocused);
        // 老配置没有 glassBlur：落 0，壁纸之上不再叠面板玻璃模糊
        assert_eq!(settings.wallpaper.glass_blur, 0.0);
        // 老配置没有 useVideoAudio：落 false，仍走 music.file
        assert!(!settings.wallpaper.music.use_video_audio);
    }

    #[test]
    fn glass_blur_clamps_out_of_range_to_zero() {
        let mut settings = WallpaperSettings {
            glass_blur: 999.0,
            ..WallpaperSettings::default()
        };
        settings.merge_missing_defaults();
        assert_eq!(settings.glass_blur, 0.0);

        let mut ok = WallpaperSettings {
            glass_blur: 12.0,
            ..WallpaperSettings::default()
        };
        ok.merge_missing_defaults();
        assert_eq!(ok.glass_blur, 12.0);
    }

    #[test]
    fn wallpaper_override_config_keeps_unset_fields_absent_through_roundtrip() {
        // 关键：部分覆盖经 Rust 反序列化 + 再序列化后，未设字段必须仍然缺席，
        // 否则前端 resolveWallpaper 的「未设回落全局」在第一次保存后就失效。
        let json = r#"{"enabled":true,"kind":"image","file":"ws.png","music":{"pauseWhenUnfocused":true}}"#;
        let config: WallpaperOverrideConfig = serde_json::from_str(json).expect("partial override");

        assert_eq!(config.enabled, Some(true));
        assert!(config.dim.is_none());
        assert!(config.video.is_none());
        assert_eq!(
            config.music.as_ref().and_then(|m| m.pause_when_unfocused),
            Some(true)
        );
        assert!(config.music.as_ref().and_then(|m| m.volume).is_none());

        let out = serde_json::to_string(&config).expect("serialize override");
        assert!(!out.contains("dim"), "未设字段不应被补进序列化结果: {out}");
        assert!(!out.contains("terminalOpacity"), "{out}");
        assert!(!out.contains("\"video\""), "{out}");
        assert!(out.contains("pauseWhenUnfocused"));
    }

    /// 老 workspace.json 是被旧代码（config: WallpaperSettings）写出的**完整**对象，
    /// 换成部分覆盖结构后必须仍能读进来，不能让老工作空间的壁纸设置炸掉。
    #[test]
    fn legacy_full_override_config_still_deserializes() {
        let json = r#"{
            "enabled":true,"kind":"image","file":"ws.png","fit":"cover",
            "opacity":1.0,"blur":0.0,"dim":0.35,"terminalOpacity":0.85,
            "video":{"autoplay":true,"playbackRate":1.0,"pauseWhenUnfocused":true,"powerSaver":"auto"},
            "music":{"enabled":false,"file":null,"volume":0.5,"loopPlayback":true,"autoplay":true}
        }"#;
        let config: WallpaperOverrideConfig = serde_json::from_str(json).expect("legacy override");

        assert_eq!(config.file.as_deref(), Some("ws.png"));
        assert_eq!(config.dim, Some(0.35));
        assert_eq!(
            config.video.as_ref().unwrap().power_saver.as_deref(),
            Some("auto")
        );
        // 老结构没有 music.pauseWhenUnfocused，读进来是 None（= 不覆盖，回落全局）
        assert!(config
            .music
            .as_ref()
            .unwrap()
            .pause_when_unfocused
            .is_none());
    }

    #[test]
    fn wallpaper_override_config_supports_full_parameter_override() {
        let json = r#"{
            "opacity":0.5,"blur":12.0,"dim":0.7,"terminalOpacity":0.4,
            "video":{"playbackRate":0.5,"pauseWhenUnfocused":false},
            "music":{"volume":0.2,"pauseWhenUnfocused":true}
        }"#;
        let config: WallpaperOverrideConfig = serde_json::from_str(json).expect("full override");

        assert_eq!(config.opacity, Some(0.5));
        assert_eq!(config.blur, Some(12.0));
        assert_eq!(config.dim, Some(0.7));
        assert_eq!(config.terminal_opacity, Some(0.4));
        assert_eq!(config.video.as_ref().unwrap().playback_rate, Some(0.5));
        assert_eq!(
            config.video.as_ref().unwrap().pause_when_unfocused,
            Some(false)
        );
        assert_eq!(config.music.as_ref().unwrap().volume, Some(0.2));
    }

    #[test]
    fn wallpaper_merge_missing_defaults_clamps_invalid_values() {
        let mut settings = WallpaperSettings {
            kind: "gif".to_string(),
            fit: "stretch".to_string(),
            opacity: 3.0,
            blur: -1.0,
            dim: f64::NAN,
            terminal_opacity: -1.0,
            ..WallpaperSettings::default()
        };
        settings.video.playback_rate = 10.0;
        settings.video.power_saver = "eco".to_string();
        settings.music.volume = 2.0;

        settings.merge_missing_defaults();

        assert_eq!(settings.kind, "none");
        assert_eq!(settings.fit, "cover");
        assert_eq!(settings.opacity, 1.0);
        assert_eq!(settings.blur, 0.0);
        assert_eq!(settings.dim, 0.35);
        assert_eq!(settings.terminal_opacity, 0.85);
        assert_eq!(settings.video.playback_rate, 1.0);
        assert_eq!(settings.video.power_saver, "auto");
        assert_eq!(settings.music.volume, 0.5);
    }

    /// terminalOpacity 下限从 0.3 放宽到 0：0 = 全透明，字直接浮在壁纸上。
    #[test]
    fn terminal_opacity_zero_is_valid_full_transparency() {
        let mut settings = WallpaperSettings {
            terminal_opacity: 0.0,
            ..WallpaperSettings::default()
        };
        settings.merge_missing_defaults();
        assert_eq!(settings.terminal_opacity, 0.0);

        let mut low = WallpaperSettings {
            terminal_opacity: 0.1,
            ..WallpaperSettings::default()
        };
        low.merge_missing_defaults();
        assert_eq!(low.terminal_opacity, 0.1);
    }

    #[test]
    fn general_disable_wsl_usage_scan_defaults_false_for_legacy_config() {
        let toml_str = r#"
            closeToTray = true
            autoStart = false
            language = "zh-CN"
        "#;
        let settings: GeneralSettings = toml::from_str(toml_str).expect("parse legacy general");
        assert!(!settings.disable_wsl_usage_scan);
        assert!(!GeneralSettings::default().disable_wsl_usage_scan);
    }

    #[test]
    fn general_show_system_resources_defaults_true_for_legacy_config() {
        let settings: GeneralSettings = toml::from_str(
            r#"
                closeToTray = true
                autoStart = false
                language = "zh-CN"
            "#,
        )
        .expect("parse legacy general");

        assert!(settings.show_system_resources);
        assert!(GeneralSettings::default().show_system_resources);
    }

    #[test]
    fn update_notifications_default_enabled_for_legacy_config() {
        let settings: AppSettings = toml::from_str("").expect("parse legacy settings");

        assert!(settings.update.notify_enabled);
        assert_eq!(settings.update.skipped_version, None);
        assert_eq!(settings.update.last_notified_at, None);
    }

    #[test]
    fn feature_tips_default_enabled_for_legacy_config() {
        let settings: AppSettings = toml::from_str("").expect("parse legacy settings");

        assert!(settings.tips.enabled);
        assert!(settings.tips.seen.is_empty());
        assert!(settings.tips.tried.is_empty());
        assert_eq!(settings.tips.dismiss_run, 0);
        assert_eq!(settings.tips.session_count, 0);
    }

    #[test]
    fn local_history_defaults_enabled_for_legacy_settings() {
        let settings: AppSettings = toml::from_str("").expect("parse legacy settings");
        assert!(settings.local_history.enabled);
        assert!(AppSettings::default().local_history.enabled);
    }

    #[test]
    fn local_history_explicit_disable_is_preserved() {
        let settings: AppSettings = toml::from_str(
            r#"
                [localHistory]
                enabled = false
            "#,
        )
        .expect("parse local history settings");
        assert!(!settings.local_history.enabled);
    }

    #[test]
    fn cli_launcher_settings_returns_trimmed_command() {
        let settings = CliLauncherSettings {
            overrides: HashMap::from([(
                "claude".to_string(),
                CliLauncherOverride {
                    command: "  C:\\Tools\\reclaude.exe  ".to_string(),
                },
            )]),
        };

        assert_eq!(
            settings.command_for("claude"),
            Some("C:\\Tools\\reclaude.exe")
        );
        assert_eq!(settings.command_for("codex"), None);
    }

    #[test]
    fn cli_launcher_merge_missing_defaults_removes_blank_commands() {
        let mut settings = CliLauncherSettings {
            overrides: HashMap::from([
                (
                    " claude ".to_string(),
                    CliLauncherOverride {
                        command: "  reclaude  ".to_string(),
                    },
                ),
                (
                    "codex".to_string(),
                    CliLauncherOverride {
                        command: "  ".to_string(),
                    },
                ),
                (
                    " ".to_string(),
                    CliLauncherOverride {
                        command: "tool".to_string(),
                    },
                ),
            ]),
        };

        settings.merge_missing_defaults();

        assert_eq!(settings.overrides.len(), 1);
        assert_eq!(settings.command_for("claude"), Some("reclaude"));
        assert_eq!(settings.command_for("codex"), None);
    }
}
