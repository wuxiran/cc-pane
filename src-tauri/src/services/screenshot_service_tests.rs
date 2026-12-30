use super::ScreenshotService;
use std::time::{Duration, SystemTime};

#[test]
fn save_image_to_dir_writes_png_and_returns_dimensions() {
    let temp = tempfile::tempdir().expect("tempdir");
    let image =
        image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).expect("image");

    let result = ScreenshotService::save_image_to_dir(&image, temp.path(), 0).expect("save");

    assert!(result.file_path.ends_with(".png"));
    assert_eq!(result.width, 2);
    assert_eq!(result.height, 1);
    assert!(
        std::path::Path::new(&result.file_path).exists(),
        "saved image should exist on disk"
    );
}

#[test]
fn screenshot_paths_do_not_collide_within_the_same_millisecond() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths: std::collections::HashSet<_> = (0..100)
        .map(|_| ScreenshotService::new_screenshot_path(temp.path()))
        .collect();
    assert_eq!(paths.len(), 100);
}

#[test]
fn crop_bounds_reject_integer_overflow_without_panicking() {
    let image = image::RgbaImage::new(2, 2);
    for (x, y, w, h) in [
        (u32::MAX, 0, 1, 1),
        (1, 0, u32::MAX, 1),
        (0, u32::MAX, 1, 1),
        (0, 1, 1, u32::MAX),
    ] {
        let result = ScreenshotService::save_cropped(&image, x, y, w, h, 0);
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("exceeds image bounds"));
    }
}

#[test]
fn cleanup_screenshots_before_removes_png_files_older_than_cutoff() {
    let temp = tempfile::tempdir().expect("tempdir");
    let stale = temp.path().join("stale.png");
    let note = temp.path().join("note.txt");

    std::fs::write(&stale, b"png").expect("stale");
    std::fs::write(&note, b"text").expect("note");

    let future_cutoff = SystemTime::now() + Duration::from_secs(60);
    ScreenshotService::cleanup_screenshots_before(temp.path(), future_cutoff).expect("cleanup");

    assert!(!stale.exists());
    assert!(note.exists());
}

#[test]
fn cleanup_screenshots_in_dir_keeps_png_files_when_retention_is_zero() {
    let temp = tempfile::tempdir().expect("tempdir");
    let png = temp.path().join("keep.png");
    std::fs::write(&png, b"png").expect("png");

    ScreenshotService::cleanup_screenshots_in_dir(temp.path(), 0).expect("cleanup");

    assert!(png.exists());
}

#[test]
fn pasted_text_is_saved_verbatim_and_expires_with_the_screenshots() {
    let temp = tempfile::tempdir().expect("tempdir");
    let text = "第一行\r\nline two\n".repeat(4_000);

    let path = ScreenshotService::save_text_to_dir(&text, temp.path(), 0).expect("save");
    let path = std::path::Path::new(&path);
    let note = temp.path().join("note.txt");
    std::fs::write(&note, b"mine").expect("note");
    assert_eq!(std::fs::read_to_string(path).expect("read"), text);

    let cutoff = SystemTime::now() + Duration::from_secs(60);
    ScreenshotService::cleanup_screenshots_before(temp.path(), cutoff).expect("cleanup");

    assert!(!path.exists());
    assert!(note.exists());
}

#[test]
fn pasted_text_reports_an_unwritable_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let blocked = temp.path().join("file");
    std::fs::write(&blocked, b"x").expect("file");

    assert!(ScreenshotService::save_text_to_dir("text", &blocked, 0).is_err());
}
