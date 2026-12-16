//! 动态壁纸改成官方插件（live-wallpaper）时的数据交接，思路同 [`super::plugin_legacy_drama`]。
//!
//! 内置版的设置在 `config.toml` 的 `[wallpaper]`，文件在 `<数据目录>/wallpapers/`。插件只能读自己的
//! `plugin-data/live-wallpaper/`，所以启动时：设置里配了视频或音乐、且还没导过，就把引用到的文件
//! **复制**进 `plugin-data/live-wallpaper/media/`，再把整段 `[wallpaper]` 设置写进
//! `legacy-import.json`（最后写，复制中途失败下次会重试）。
//!
//! 直接按 TOML 读原始表，不依赖 `WallpaperSettings` 模型——那些代码删掉后这里照样能跑。
//! 幂等、从不删除或改动原文件和原设置。工作空间级的壁纸覆盖不在交接范围内。

use crate::utils::{AppError, AppResult};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

pub const WALLPAPER_PLUGIN_ID: &str = "live-wallpaper";
pub const LEGACY_IMPORT_FILE: &str = "legacy-import.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LegacyWallpaperExport {
    Exported {
        path: PathBuf,
        /// 复制进 media/ 的文件名。
        copied: Vec<String>,
        /// 设置里引用了、但 wallpapers/ 里找不到的文件。
        missing: Vec<String>,
    },
    AlreadyExported,
    /// 没有 config.toml、没有 `[wallpaper]`，或既没配视频也没配音乐。
    NothingToExport,
}

fn non_empty(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// 设置里的文件名只认单段文件名（受控的 uuid 名），带路径分隔符或 `..` 的一律不碰。
fn plain_file_name(name: &str) -> bool {
    !name.contains('/')
        && !name.contains('\\')
        && name != "."
        && name != ".."
        && !name.starts_with('.')
}

/// 复制一个文件；目标已存在（上次复制过）就跳过。
fn copy_into(source: &Path, media: &Path, name: &str) -> AppResult<()> {
    let dest = media.join(name);
    if dest.is_file() {
        return Ok(());
    }
    let tmp = media.join(format!(".{name}.tmp"));
    fs::copy(source, &tmp)?;
    if let Err(err) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

pub fn export_legacy_wallpaper(
    config_path: &Path,
    wallpapers_dir: &Path,
    plugin_data_root: &Path,
) -> AppResult<LegacyWallpaperExport> {
    let dir = plugin_data_root.join(WALLPAPER_PLUGIN_ID);
    let path = dir.join(LEGACY_IMPORT_FILE);
    if path.exists() {
        return Ok(LegacyWallpaperExport::AlreadyExported);
    }
    let Ok(text) = fs::read_to_string(config_path) else {
        return Ok(LegacyWallpaperExport::NothingToExport);
    };
    let config: toml::Value =
        toml::from_str(&text).map_err(|e| AppError::from(format!("config.toml 解析失败：{e}")))?;
    let Some(table) = config.get("wallpaper") else {
        return Ok(LegacyWallpaperExport::NothingToExport);
    };
    let settings = serde_json::to_value(table).map_err(|e| AppError::from(e.to_string()))?;

    let kind = non_empty(settings.get("kind")).unwrap_or("none");
    let main_file = non_empty(settings.get("file"));
    let music_file = non_empty(settings.get("music").and_then(|m| m.get("file")));
    let has_video = kind == "video" && main_file.is_some();
    if !has_video && music_file.is_none() {
        return Ok(LegacyWallpaperExport::NothingToExport);
    }

    let media = dir.join("media");
    fs::create_dir_all(&media)?;
    let mut copied = Vec::new();
    let mut missing = Vec::new();
    let mut take = |name: Option<&str>| -> AppResult<Option<String>> {
        let Some(name) = name else { return Ok(None) };
        let source = wallpapers_dir.join(name);
        if !plain_file_name(name) || !source.is_file() {
            missing.push(name.to_string());
            return Ok(None);
        }
        copy_into(&source, &media, name)?;
        copied.push(name.to_string());
        Ok(Some(name.to_string()))
    };
    // 图片壁纸也一并带走：插件接手后用户切回图片不至于丢
    let main_media = take(main_file)?;
    let music_media = if music_file == main_file {
        main_media.clone()
    } else {
        take(music_file)?
    };

    let payload = json!({
        "settings": settings,
        "media": { "file": main_media, "musicFile": music_media },
        "missing": missing,
        "exportedAt": chrono::Utc::now().to_rfc3339(),
        "source": "config.toml [wallpaper]",
    });
    let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| AppError::from(e.to_string()))?;
    let tmp = dir.join(format!(".{LEGACY_IMPORT_FILE}.tmp"));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path)?;
    if !missing.is_empty() {
        warn!(
            ?missing,
            "plugin: legacy wallpaper files referenced by settings are missing"
        );
    }
    info!(path = %path.display(), ?copied, "plugin: exported legacy wallpaper settings for the live-wallpaper plugin");
    Ok(LegacyWallpaperExport::Exported {
        path,
        copied,
        missing,
    })
}

#[cfg(test)]
#[path = "plugin_legacy_wallpaper_tests.rs"]
mod tests;
