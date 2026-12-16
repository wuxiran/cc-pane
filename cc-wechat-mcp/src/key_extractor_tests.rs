use super::*;

#[test]
fn potential_key_filters() {
    // 全 0：distinct 太少
    assert!(!is_potential_key(&[0u8; 32]));
    // 全可打印 ASCII：printable 太多
    assert!(!is_potential_key(b"abcdefghijklmnopqrstuvwxyzABCDEF"));
    // 高熵二进制密钥：通过
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(200);
    }
    assert!(is_potential_key(&k));
    // 长度不对
    assert!(!is_potential_key(&[1, 2, 3]));
}

#[test]
fn verify_candidates_finds_xor_key() {
    // 造一个库头，真正密钥 = raw XOR internal
    let salt = vec![0x11u8; sqlcipher::SALT_SZ];
    let raw = [0x55u8; 32];
    let internal = [0xAAu8; 32];
    let real: Vec<u8> = raw
        .iter()
        .zip(internal.iter())
        .map(|(a, b)| a ^ b)
        .collect();
    // 用 real 造一页密文（借用 sqlcipher 测试里的 encrypt 思路：这里只需 first page 的 HMAC 对）
    let first_page = make_valid_first_page(&real, &salt);
    let hit = verify_candidates(&first_page, &salt, &[raw], &[internal]).unwrap();
    assert_eq!(hit, sqlcipher::bytes_to_hex(&real));
}

/// 用给定 raw_key/salt 造一张能通过 verify_key 的第 1 页（仅 HMAC 正确即可）。
fn make_valid_first_page(raw_key: &[u8], salt: &[u8]) -> Vec<u8> {
    use hmac::{Hmac, Mac};
    use sha2::Sha512;
    let (enc_key, _) = sqlcipher::derive_keys(raw_key, salt);
    // 复算 mac_key：salt XOR 0x3a，PBKDF2 2 次
    let mac_salt: Vec<u8> = salt.iter().map(|b| b ^ 0x3a).collect();
    let mut mac_key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha512>(&enc_key, &mac_salt, sqlcipher::HMAC_KDF_ITER, &mut mac_key);

    let mut page = vec![0u8; sqlcipher::PAGE_SIZE];
    page[..salt.len()].copy_from_slice(salt);
    let end = sqlcipher::PAGE_SIZE - sqlcipher::RESERVE + sqlcipher::IV_SZ;
    let mut mac = <Hmac<Sha512> as Mac>::new_from_slice(&mac_key).unwrap();
    mac.update(&page[sqlcipher::SALT_SZ..end]);
    mac.update(&1u32.to_le_bytes());
    let digest = mac.finalize().into_bytes();
    page[end..end + sqlcipher::HMAC_SZ].copy_from_slice(&digest);
    page
}
