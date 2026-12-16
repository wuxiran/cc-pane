use super::*;

#[test]
fn key_is_created_once_and_reused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested").join("redact-gateway.key");
    let first = load_or_create(&path).unwrap();
    let second = load_or_create(&path).unwrap();
    assert_eq!(first, second);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn non_ascii_key_text_is_rejected_without_panicking() {
    // 64 字节但含多字节字符：按字节切片会切到字符中间。
    let text = format!("é{}", "0".repeat(62));
    assert_eq!(text.len(), KEY_HEX_LEN);
    assert!(parse(&text).is_none());
}

#[test]
fn malformed_key_is_an_error_not_a_silent_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("redact-gateway.key");
    std::fs::write(&path, "garbage").unwrap();
    assert!(load_or_create(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "garbage");
}
