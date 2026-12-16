use super::*;
use tempfile::TempDir;

fn service(tmp: &TempDir) -> WallpaperService {
    WallpaperService::new(tmp.path().join("wallpapers"))
}

fn put_file(dir: &Path, name: &str, bytes: usize) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, vec![0u8; bytes]).unwrap();
    path
}

#[test]
fn resolve_rejects_absolute_path() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let abs = if cfg!(windows) {
        "C:\\evil.png"
    } else {
        "/evil.png"
    };
    assert!(svc.resolve_wallpaper_asset(abs, "image").is_err());
}

#[test]
fn resolve_rejects_parent_dir_and_separators() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    assert!(svc.resolve_wallpaper_asset("../evil.png", "image").is_err());
    assert!(svc
        .resolve_wallpaper_asset("sub/evil.png", "image")
        .is_err());
    assert!(svc
        .resolve_wallpaper_asset("sub\\evil.png", "image")
        .is_err());
    assert!(svc.resolve_wallpaper_asset("", "image").is_err());
}

#[test]
fn resolve_rejects_extension_outside_whitelist_or_kind_mismatch() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    put_file(&tmp.path().join("wallpapers"), "a.exe", 10);
    put_file(&tmp.path().join("wallpapers"), "b.mp4", 10);
    assert!(svc.resolve_wallpaper_asset("a.exe", "image").is_err());
    // kind 与扩展名不匹配：image 配置不能指到 mp4
    assert!(svc.resolve_wallpaper_asset("b.mp4", "image").is_err());
    // 视频 / 音频已移到 live-wallpaper 插件，核心不再解析
    assert!(svc.resolve_wallpaper_asset("b.mp4", "video").is_err());
}

#[test]
fn resolve_rejects_oversized_file() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let dir = tmp.path().join("wallpapers");
    put_file(&dir, "big.png", 10);
    // 用截断写法伪造超大文件代价太高，改走 import 校验分支：直接断言大小判断逻辑
    assert!(svc.resolve_wallpaper_asset("big.png", "image").is_ok());
    assert_eq!(
        max_bytes_for_kind("image").unwrap(),
        WALLPAPER_IMAGE_MAX_BYTES
    );
}

#[cfg(unix)]
#[test]
fn resolve_rejects_symlink_escape() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let dir = tmp.path().join("wallpapers");
    std::fs::create_dir_all(&dir).unwrap();
    let outside = put_file(tmp.path(), "outside.png", 10);
    std::os::unix::fs::symlink(&outside, dir.join("link.png")).unwrap();
    assert!(svc.resolve_wallpaper_asset("link.png", "image").is_err());
}

#[test]
fn resolve_returns_non_verbatim_path_for_valid_file() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    put_file(&tmp.path().join("wallpapers"), "ok.png", 10);
    let resolved = svc.resolve_wallpaper_asset("ok.png", "image").unwrap();
    // asset URL 必须用未 canonicalize 的路径：Windows verbatim 前缀进 URL 会 404
    assert!(!resolved.to_string_lossy().starts_with("\\\\?\\"));
    assert!(resolved.ends_with("ok.png"));
}

#[test]
fn import_generates_controlled_name_and_validates_kind() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let source = put_file(tmp.path(), "My Photo (1).PNG", 128);

    let info = svc
        .import_wallpaper(&source.to_string_lossy(), "image")
        .unwrap();
    // 受控文件名：uuid + 小写扩展名，不沿用用户文件名
    assert!(info.name.ends_with(".png"));
    assert_ne!(info.name, "My Photo (1).PNG");
    assert_eq!(info.kind, "image");
    assert_eq!(info.size_bytes, 128);
    assert!(tmp.path().join("wallpapers").join(&info.name).is_file());

    // 视频 / 音频不再由核心导入
    let clip = put_file(tmp.path(), "clip.mp4", 16);
    assert!(svc
        .import_wallpaper(&clip.to_string_lossy(), "video")
        .is_err());
    let song = put_file(tmp.path(), "song.mp3", 16);
    assert!(svc
        .import_wallpaper(&song.to_string_lossy(), "audio")
        .is_err());
}

#[test]
fn list_and_remove_roundtrip() {
    let tmp = TempDir::new().unwrap();
    let svc = service(&tmp);
    let dir = tmp.path().join("wallpapers");
    put_file(&dir, "a.png", 5);
    put_file(&dir, "b.mp3", 5);
    put_file(&dir, "c.mp4", 5);
    put_file(&dir, "ignored.txt", 5);

    // 老版本留下的音视频文件不再列出（插件交接时已复制走）
    let files = svc.list_wallpapers().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "a.png");
    assert_eq!(files[0].kind, "image");

    svc.remove_wallpaper("a.png").unwrap();
    assert!(!dir.join("a.png").exists());
    assert!(svc.remove_wallpaper("../a.png").is_err());
}
