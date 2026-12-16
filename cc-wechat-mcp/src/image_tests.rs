use super::*;

#[test]
fn detect_ext_basics() {
    assert_eq!(detect_ext(b"\xff\xd8\xff\xe0jfif"), Some("jpg"));
    assert_eq!(detect_ext(b"\x89PNG\r\n"), Some("png"));
    assert_eq!(detect_ext(b"RIFF\x00\x00\x00\x00WEBPVP8"), Some("webp"));
    assert_eq!(detect_ext(b"nope"), None);
}

#[test]
fn packed_name_extracts_hex32() {
    let mut packed = vec![0u8, 1, 2];
    packed.extend_from_slice(b"0123456789abcdef0123456789abcdef");
    packed.extend_from_slice(b"tail");
    assert_eq!(
        image_name_from_packed(&packed).as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert_eq!(image_name_from_packed(b"short"), None);
}

#[test]
fn old_xor_roundtrip() {
    // 构造一张被单字节 XOR 的 JPEG，验证自动反推。
    let mut jpg = vec![0xFFu8, 0xD8, 0xFF, 0xE0, 0x11, 0x22, 0x33];
    let k = 0x5A;
    let enc: Vec<u8> = jpg.iter().map(|b| b ^ k).collect();
    let dec = decrypt_dat(&enc, None, None).unwrap();
    assert_eq!(dec, jpg);
    jpg.clear();
}

/// 构造一个 V2 .dat（纯 AES 段，无 xor 尾），验证解密还原明文。
#[test]
fn v2_dat_roundtrip() {
    use aes::cipher::{BlockEncrypt, KeyInit};
    let key = b"0123456789abcdef"; // 16 字节 ASCII
    let plain = b"\xff\xd8\xff\xe0hello-jpeg-body!"; // 16 字节，正好一块
    let aes_size = plain.len();
    let aligned = aes_size + (16 - aes_size % 16); // 32：多补一块

    // 加密：对 aligned 长度的明文（PKCS7 补一整块 0x10）做 ECB
    let mut buf = plain.to_vec();
    buf.extend(std::iter::repeat(16u8).take(aligned - aes_size));
    let cipher = aes::Aes128::new_from_slice(key).unwrap();
    for chunk in buf.chunks_exact_mut(16) {
        let mut blk = GenericArray::clone_from_slice(chunk);
        cipher.encrypt_block(&mut blk);
        chunk.copy_from_slice(&blk);
    }

    let mut dat = Vec::new();
    dat.extend_from_slice(V2_SIG); // 6
    dat.extend_from_slice(&(aes_size as u32).to_le_bytes()); // 4
    dat.extend_from_slice(&0u32.to_le_bytes()); // xor_size=0
    dat.push(0); // 第 15 字节
    assert_eq!(dat.len(), HDR_SZ);
    dat.extend_from_slice(&buf);

    let dec = decrypt_dat(&dat, Some(key), Some(0x12)).unwrap();
    assert_eq!(&dec, plain);
    assert_eq!(detect_ext(&dec), Some("jpg"));
}

#[test]
fn aes_key_for_uin_is_hex_prefix() {
    // md5("10000wxid_x") 的前 16 个 hex 字符
    let key = aes_key_for_uin(10000, b"wxid_x");
    assert_eq!(key.len(), 16);
    assert!(key.iter().all(|&b| b.is_ascii_hexdigit()));
}
