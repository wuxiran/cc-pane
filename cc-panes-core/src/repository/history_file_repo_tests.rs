use super::*;

#[test]
fn test_escape_like_plain_string() {
    assert_eq!(escape_like_pattern("src/main.rs"), "src/main.rs");
}

#[test]
fn test_escape_like_percent() {
    assert_eq!(escape_like_pattern("100%done"), "100\\%done");
}

#[test]
fn test_escape_like_underscore() {
    assert_eq!(escape_like_pattern("file_name"), "file\\_name");
}

#[test]
fn test_escape_like_backslash() {
    assert_eq!(escape_like_pattern("path\\to\\file"), "path\\\\to\\\\file");
}

#[test]
fn test_escape_like_all_special() {
    // 含全部三种特殊字符
    assert_eq!(escape_like_pattern("a\\b%c_d"), "a\\\\b\\%c\\_d");
}

#[test]
fn test_escape_like_empty() {
    assert_eq!(escape_like_pattern(""), "");
}
