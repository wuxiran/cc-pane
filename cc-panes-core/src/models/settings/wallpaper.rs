//! 主区壁纸设置与工作空间覆盖。

use serde::{Deserialize, Serialize};

/// 主区壁纸设置（静态图片）。
///
/// 每个字段都必须带 `#[serde(default)]`：老 config.toml 不含 [wallpaper] 子键时
/// 反序列化要能整体回落默认，缺任何一个 default 都会让老配置升级直接失败。
///
/// 视频壁纸与背景音乐已移到官方插件 `live-wallpaper`（`plugins/live-wallpaper`）。
/// 老配置里的 `kind = "video"`、`[wallpaper.video]`、`[wallpaper.music]` 照常能读：
/// `kind` 原样保留（核心把 `"video"` 当作没有壁纸），两个子表作为不透明的
/// `legacy_video` / `legacy_music` 原样写回——启动时的插件数据交接
/// （`plugin_legacy_wallpaper`）按原始 TOML 读这些键，不能在交接前被任何一次
/// 保存（窗口几何、设置页）抹掉。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperSettings {
    #[serde(default)]
    pub enabled: bool,
    /// "none" | "image"；`"video"` 只出现在老配置里，核心按没有壁纸处理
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
    /// `backdrop-filter: blur(--app-glass-blur)` 会直接糊在壁纸上。
    /// 这个值在壁纸激活时接管该 token，默认 0 = 壁纸之上不再叠玻璃模糊。
    #[serde(default)]
    pub glass_blur: f64,
    /// 旧版视频壁纸设置（`[wallpaper.video]`），核心不再使用，只原样保留。
    #[serde(default, rename = "video", skip_serializing_if = "Option::is_none")]
    pub legacy_video: Option<serde_json::Value>,
    /// 旧版背景音乐设置（`[wallpaper.music]`），核心不再使用，只原样保留。
    #[serde(default, rename = "music", skip_serializing_if = "Option::is_none")]
    pub legacy_music: Option<serde_json::Value>,
}

/// 工作空间壁纸覆盖配置：**每个字段都是 Option**，未设 = 回落全局。
///
/// 不能复用 `WallpaperSettings`：它每个字段都带 `serde(default)`，部分覆盖一旦
/// 经 Rust 反序列化就会被补成完整对象写回 workspace.json，
/// 「未设字段回落全局」的语义会在第一次保存后永久失效。
///
/// 老 workspace.json 里的 `video` / `music` 覆盖（动态壁纸已移到插件）读入时忽略。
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
            legacy_video: None,
            legacy_music: None,
        }
    }
}

impl WallpaperSettings {
    pub fn merge_missing_defaults(&mut self) {
        // "video" 是老配置的值：原样保留给插件交接，核心当作没有壁纸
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
        // TOML 存不了 null：前端往返时万一带进 null，保存会整份失败
        for legacy in [&mut self.legacy_video, &mut self.legacy_music] {
            if let Some(value) = legacy.as_mut() {
                strip_json_nulls(value);
            }
        }
    }

    /// 前端提交的设置不带（或带丢了）旧版视频 / 音乐子表时，沿用当前值：
    /// 这两块只为插件交接原样保留，界面上已没有入口改它们。
    pub fn keep_legacy_from(&mut self, current: &WallpaperSettings) {
        if self.legacy_video.is_none() {
            self.legacy_video = current.legacy_video.clone();
        }
        if self.legacy_music.is_none() {
            self.legacy_music = current.legacy_music.clone();
        }
    }
}

fn strip_json_nulls(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.retain(|_, entry| !entry.is_null());
            map.values_mut().for_each(strip_json_nulls);
        }
        serde_json::Value::Array(items) => {
            items.retain(|entry| !entry.is_null());
            items.iter_mut().for_each(strip_json_nulls);
        }
        _ => {}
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
