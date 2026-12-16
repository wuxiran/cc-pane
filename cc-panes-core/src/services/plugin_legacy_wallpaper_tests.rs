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
        export_legacy_wallpaper(&e.wallpapers.join("nope.toml"), &e.wallpapers, &e.data).unwrap(),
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
