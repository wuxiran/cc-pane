use super::*;

#[test]
fn test_verify_token_valid() {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer abc123".parse().unwrap());
    assert!(verify_token(&headers, "abc123"));
}

#[test]
fn test_verify_token_invalid() {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer wrong".parse().unwrap());
    assert!(!verify_token(&headers, "abc123"));
}

#[test]
fn test_verify_token_missing() {
    let headers = HeaderMap::new();
    assert!(!verify_token(&headers, "abc123"));
}

#[test]
fn test_verify_token_no_bearer_prefix() {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "abc123".parse().unwrap());
    assert!(!verify_token(&headers, "abc123"));
}
