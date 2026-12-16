use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ccpanes-attach-{name}-{}", random_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn saves_png_and_jpeg_with_matching_extension() {
    let dir = temp_dir("ok");
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
    let path = save_image(&dir, &STANDARD.encode(png)).unwrap();
    assert!(path.starts_with(&dir));
    assert_eq!(path.extension().unwrap(), "png");
    assert!(path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("screenshot_"));
    assert_eq!(std::fs::read(&path).unwrap(), png);
    let jpg = save_image(&dir, &STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0])).unwrap();
    assert_eq!(jpg.extension().unwrap(), "jpg");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rejects_non_images_and_bad_base64_without_writing() {
    let dir = temp_dir("bad");
    assert_eq!(
        save_image(&dir, "not base64!").unwrap_err().0,
        StatusCode::BAD_REQUEST
    );
    let err = save_image(&dir, &STANDARD.encode(b"#!/bin/sh\nrm -rf /")).unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rejects_oversized_payload() {
    let dir = temp_dir("big");
    let huge = "A".repeat(BODY_LIMIT);
    assert_eq!(
        save_image(&dir, &huge).unwrap_err().0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saves_any_file_under_a_shell_safe_name() {
    let dir = temp_dir("file");
    let path = save_file(
        &dir,
        &STANDARD.encode(b"hello"),
        "../../etc/my report (v2).pdf",
    )
    .unwrap();
    assert!(path.starts_with(&dir));
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    assert!(name.ends_with("_my_report__v2_.pdf"), "{name}");
    assert!(!name.contains(' ') && !name.contains('/'));
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn file_names_keep_unicode_and_fall_back_when_empty() {
    assert_eq!(safe_file_name("需求说明.docx"), "需求说明.docx");
    assert_eq!(safe_file_name("..."), "file");
    assert_eq!(safe_file_name(".env"), "env");
    assert_eq!(safe_file_name("a'b\"c;d.txt"), "a_b_c_d.txt");
}
