use super::*;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn browser_pbkdf2_matches_reference_implementation() {
    // 期望值来自 Python `hashlib.pbkdf2_hmac("sha1", pw, b"saltysalt", 1003, 16)`。
    assert_eq!(
        hex(&derive_key(b"peanuts")),
        "d9a09d499b4e1b7461f28e67972c6dbd"
    );
}

#[test]
fn browser_decrypt_roundtrip_pre_v24() {
    let key = derive_key(b"test-password");
    let ct = encrypt_for_test(&key, ".example.com", "session=abc", 23);
    assert_eq!(decrypt_cookie_value(&key, &ct, 23).unwrap(), "session=abc");
}

#[test]
fn browser_decrypt_v24_strips_host_digest() {
    let key = derive_key(b"test-password");
    let ct = encrypt_for_test(&key, ".example.com", "tok", 24);
    assert_eq!(decrypt_cookie_value(&key, &ct, 24).unwrap(), "tok");
    // 若误当旧版本解，会把 32 字节摘要当明文 → 大概率非 UTF-8 或不相等
    assert_ne!(
        decrypt_cookie_value(&key, &ct, 23).ok().as_deref(),
        Some("tok")
    );
}

#[test]
fn browser_decrypt_v24_empty_value() {
    let key = derive_key(b"pw");
    let ct = encrypt_for_test(&key, "example.com", "", 24);
    assert_eq!(decrypt_cookie_value(&key, &ct, 24).unwrap(), "");
}

#[test]
fn browser_decrypt_rejects_wrong_key_and_prefix() {
    let key = derive_key(b"right");
    let ct = encrypt_for_test(&key, "a.com", "value-long-enough-0123456789", 23);
    let wrong = derive_key(b"wrong");
    assert!(decrypt_cookie_value(&wrong, &ct, 23).is_err());
    let mut v20 = ct.clone();
    v20[1] = b'2';
    assert_eq!(
        decrypt_cookie_value(&key, &v20, 23),
        Err(DecryptError::UnsupportedVersion)
    );
    assert_eq!(
        decrypt_cookie_value(&key, b"v10abc", 23),
        Err(DecryptError::BadCiphertext)
    );
}
