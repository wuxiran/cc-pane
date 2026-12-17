use super::*;

#[test]
fn validate_identifier_rejects_injection() {
    assert!(validate_identifier("Msg_abc123").is_ok());
    assert!(validate_identifier("_x").is_ok());
    assert!(validate_identifier("1abc").is_err());
    assert!(validate_identifier("a b").is_err());
    assert!(validate_identifier("a;drop").is_err());
    assert!(validate_identifier("").is_err());
}

#[test]
fn md5_table_name_matches_known_vector() {
    // md5("hello") = 5d41402abc4b2a76b9719d911017c592
    assert_eq!(md5_hex(b"hello"), "5d41402abc4b2a76b9719d911017c592");
}

#[test]
fn conversation_map_links_table_to_wxid() {
    let wxid = "wxid_test123".to_string();
    let table = format!("Msg_{}", md5_hex(wxid.as_bytes()));
    let map = build_table_conversation_map(
        std::slice::from_ref(&wxid),
        &[table.clone(), "Msg_other".into()],
    );
    assert_eq!(map.get(&table), Some(&wxid));
    assert_eq!(map.len(), 1);
}

/// 构造一个 raw-block zstd 帧（单段 + 原始块），验证解压。
fn raw_zstd(payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 256);
    let mut v = vec![0x28, 0xB5, 0x2F, 0xFD];
    v.push(0x20); // 单段，FCS 1 字节
    v.push(payload.len() as u8);
    let bh = ((payload.len() as u32) << 3) | 1; // raw block, last block
    v.push((bh & 0xFF) as u8);
    v.push(((bh >> 8) & 0xFF) as u8);
    v.push(((bh >> 16) & 0xFF) as u8);
    v.extend_from_slice(payload);
    v
}

#[test]
fn decode_content_handles_zstd_and_plain() {
    let text = "你好abc".as_bytes();
    let frame = raw_zstd(text);
    assert_eq!(decode_content(&frame, 1), "你好abc");
    // flag=0 走 UTF-8 直读
    assert_eq!(decode_content(b"plain", 0), "plain");
    // 坏 zstd 不 panic，回退 lossy
    let _ = decode_content(b"\x28\xB5\x2F\xFDbroken", 1);
}
