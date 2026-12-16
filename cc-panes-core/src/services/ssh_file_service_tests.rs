use super::*;

#[test]
fn entry_names_reject_path_traversal_and_separators() {
    for invalid in ["", ".", "..", " nested", "nested ", "a/b", "a\\b"] {
        assert!(
            validate_entry_name(invalid).is_err(),
            "accepted {invalid:?}"
        );
    }
    assert!(validate_entry_name("src").is_ok());
    assert!(validate_entry_name(".env").is_ok());
}

#[test]
fn language_detection_handles_common_remote_files() {
    assert_eq!(
        language_from_path("/srv/app/main.rs").as_deref(),
        Some("rust")
    );
    assert_eq!(
        language_from_path("/srv/app/README.md").as_deref(),
        Some("markdown")
    );
    assert_eq!(language_from_path("/srv/app/data.bin"), None);
}

#[test]
fn image_preview_detects_supported_mime_types() {
    assert_eq!(image_mime_type("/srv/logo.PNG"), Some("image/png"));
    assert_eq!(image_mime_type("/srv/photo.jpeg"), Some("image/jpeg"));
    assert_eq!(image_mime_type("/srv/vector.svg"), None);
}

#[test]
fn remote_path_helpers_keep_posix_paths_on_windows() {
    assert_eq!(
        display_path(&join_remote_path(Path::new("/root"), "src")),
        "/root/src"
    );
    assert_eq!(
        display_path(&join_remote_path(Path::new("/"), "etc")),
        "/etc"
    );
    assert_eq!(
        parent_remote_path(Path::new("/root/src"))
            .as_deref()
            .map(display_path),
        Some("/root".to_string())
    );
    assert_eq!(
        parent_remote_path(Path::new("/root"))
            .as_deref()
            .map(display_path),
        Some("/".to_string())
    );
}

#[test]
fn formats_remote_permissions_for_file_lists() {
    assert_eq!(format_permissions(0o100755), "rwxr-xr-x");
    assert_eq!(format_permissions(0o100640), "rw-r-----");
}
