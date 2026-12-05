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

fn non_empty<'a>(value: Option<&'a Value>) -> Option<&'a str> {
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
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct Env {
        _tmp: TempDir,
        config: PathBuf,
        wallpapers: PathBuf,
        data: PathBuf,
    }

    fn env(config: &str) -> Env {
        let tmp = TempDir::new().unwrap();
        let config_path = tmp.path().join("config.toml");
        fs::write(&config_path, config).unwrap();
        let wallpapers = tmp.path().join("wallpapers");
        fs::create_dir_all(&wallpapers).unwrap();
        Env {
            config: config_path,
            wallpapers,
            data: tmp.path().join("plugin-data"),
            _tmp: tmp,
        }
    }

    const VIDEO_AND_MUSIC: &str = r#"
[general]
language = "zh-CN"

[wallpaper]
enabled = true
kind = "video"
file = "abc.mp4"
opacity = 0.8
glassBlur = 6.0

[wallpaper.video]
autoplay = true
playbackRate = 1.5

[wallpaper.music]
enabled = true
file = "song.mp3"
volume = 0.4
loopPlayback = false
"#;

    #[test]
    fn copies_files_writes_settings_once_and_keeps_originals() {
        let e = env(VIDEO_AND_MUSIC);
        fs::write(e.wallpapers.join("abc.mp4"), b"video").unwrap();
        fs::write(e.wallpapers.join("song.mp3"), b"music").unwrap();

        let result = export_legacy_wallpaper(&e.config, &e.wallpapers, &e.data).unwrap();
        let LegacyWallpaperExport::Exported {
            path,
            copied,
            missing,
        } = result
        else {
            panic!("expected export, got {result:?}");
        };
        assert_eq!(copied, vec!["abc.mp4", "song.mp3"]);
        assert!(missing.is_empty());
        let media = e.data.join("live-wallpaper/media");
        assert_eq!(fs::read(media.join("abc.mp4")).unwrap(), b"video");
        assert_eq!(fs::read(media.join("song.mp3")).unwrap(), b"music");
        // 原文件和原设置不动
        assert!(e.wallpapers.join("abc.mp4").is_file());
        assert_eq!(fs::read_to_string(&e.config).unwrap(), VIDEO_AND_MUSIC);

        let json: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["settings"]["kind"], "video");
        assert_eq!(json["settings"]["glassBlur"], 6.0);
        assert_eq!(json["settings"]["video"]["playbackRate"], 1.5);
        assert_eq!(json["settings"]["music"]["volume"], 0.4);
        assert_eq!(json["settings"]["music"]["loopPlayback"], false);
        assert_eq!(json["media"]["file"], "abc.mp4");
        assert_eq!(json["media"]["musicFile"], "song.mp3");

        // 幂等：第二次不再动
        fs::write(&path, "{}").unwrap();
        assert_eq!(
            export_legacy_wallpaper(&e.config, &e.wallpapers, &e.data).unwrap(),
            LegacyWallpaperExport::AlreadyExported
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
    }

    #[test]
    fn missing_files_are_reported_not_fatal() {
        let e = env(VIDEO_AND_MUSIC);
        fs::write(e.wallpapers.join("song.mp3"), b"music").unwrap();
        let result = export_legacy_wallpaper(&e.config, &e.wallpapers, &e.data).unwrap();
        let LegacyWallpaperExport::Exported {
            copied,
            missing,
            path,
        } = result
        else {
            panic!("expected export");
        };
        assert_eq!(copied, vec!["song.mp3"]);
        assert_eq!(missing, vec!["abc.mp4"]);
        let json: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(json["media"]["file"], Value::Null);
    }

    #[test]
    fn nothing_to_export_without_video_or_music() {
        for config in [
            "",
            "[general]\nlanguage = \"en\"\n",
            "[wallpaper]\nkind = \"image\"\nfile = \"a.png\"\n",
            "[wallpaper]\nkind = \"video\"\n",
        ] {
            let e = env(config);
            assert_eq!(
                export_legacy_wallpaper(&e.config, &e.wallpapers, &e.data).unwrap(),
                LegacyWallpaperExport::NothingToExport,
                "{config}"
            );
            assert!(!e.data.join("live-wallpaper").exists());
        }
        let e = env(VIDEO_AND_MUSIC);
        assert_eq!(
            export_legacy_wallpaper(&e.wallpapers.join("nope.toml"), &e.wallpapers, &e.data)
                .unwrap(),
            LegacyWallpaperExport::NothingToExport
        );
    }

    #[test]
    fn refuses_path_like_file_names() {
        let e = env("[wallpaper]\nkind = \"video\"\nfile = \"../secret.mp4\"\n");
        fs::write(e.wallpapers.join("../secret.mp4"), b"x").unwrap();
        let result = export_legacy_wallpaper(&e.config, &e.wallpapers, &e.data).unwrap();
        let LegacyWallpaperExport::Exported {
            copied, missing, ..
        } = result
        else {
            panic!("expected export");
        };
        assert!(copied.is_empty());
        assert_eq!(missing, vec!["../secret.mp4"]);
    }
}
