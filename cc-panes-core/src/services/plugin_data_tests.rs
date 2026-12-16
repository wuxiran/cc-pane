use super::*;

#[test]
fn keys_reject_traversal_and_odd_characters() {
    for ok in ["projects", "drama.v1", "a_b-c", "legacy-import", "9"] {
        assert!(validate_key(ok).is_ok(), "{ok}");
    }
    for bad in [
        "", "../x", "a/b", "a\\b", ".hidden", "-x", "a..b", "中文", "a b", "a:b",
    ] {
        assert!(validate_key(bad).is_err(), "{bad}");
    }
    assert!(validate_key(&"k".repeat(MAX_KEY_LEN + 1)).is_err());
}

#[test]
fn media_names_are_sanitized() {
    assert_eq!(sanitize_media_name("my clip.mp4"), "my-clip.mp4");
    assert_eq!(sanitize_media_name("passwd..txt"), "passwd.txt");
    assert!(sanitize_media_name("视频.MP4").starts_with("media-"));
    assert!(sanitize_media_name("视频.MP4").ends_with(".mp4"));
    assert!(validate_media_name(&sanitize_media_name("视频.mp4")).is_ok());
    assert!(sanitize_media_name("noext").ends_with(".bin"));
}
