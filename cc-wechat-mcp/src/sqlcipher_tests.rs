use super::*;
use cbc::cipher::{block_padding::NoPadding, BlockEncryptMut, KeyIvInit};

type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;

/// 按 SQLCipher-4 规格把明文造成密文页，供往返测试。
fn encrypt(plaintext: &[u8], raw_key: &[u8], salt: &[u8]) -> Vec<u8> {
    let (enc_key, mac_key) = derive_keys(raw_key, salt);
    let n = plaintext.len() / PAGE_SIZE;
    let mut out = Vec::new();
    for i in 0..n {
        let l = &plaintext[i * PAGE_SIZE..(i + 1) * PAGE_SIZE];
        let start = if i == 0 { SALT_SZ } else { 0 };
        let content = &l[start..PAGE_SIZE - RESERVE];
        let iv = [((i as u8).wrapping_mul(7)).wrapping_add(1); IV_SZ];
        let mut buf = content.to_vec();
        Aes256CbcEnc::new(enc_key[..].into(), iv[..].into())
            .encrypt_padded_mut::<NoPadding>(&mut buf, content.len())
            .unwrap();
        let mut page = vec![0u8; PAGE_SIZE];
        if i == 0 {
            page[0..SALT_SZ].copy_from_slice(salt);
        }
        page[start..start + buf.len()].copy_from_slice(&buf);
        page[PAGE_SIZE - RESERVE..PAGE_SIZE - RESERVE + IV_SZ].copy_from_slice(&iv);
        let h = page_hmac(&mac_key, &page, (i + 1) as u32, start);
        let ho = PAGE_SIZE - RESERVE + IV_SZ;
        page[ho..ho + HMAC_SZ].copy_from_slice(&h);
        out.extend_from_slice(&page);
    }
    out
}

fn deterministic_bytes(n: usize, seed: u8) -> Vec<u8> {
    // 可复现的伪随机填充（xorshift，周期足够长，避免周期性误导），不引 rand 依赖。
    let mut v = Vec::with_capacity(n);
    let mut x: u32 = 0x9E37_79B9 ^ (seed as u32).wrapping_mul(2654435761);
    for _ in 0..n {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        v.push((x & 0xFF) as u8);
    }
    v
}

#[test]
fn roundtrip_verify_and_decrypt() {
    let raw_key = deterministic_bytes(32, 3);
    let salt = deterministic_bytes(16, 9);
    let plain = deterministic_bytes(3 * PAGE_SIZE, 42);
    let enc = encrypt(&plain, &raw_key, &salt);
    assert_eq!(&enc[..SALT_SZ], &salt[..]);

    // verify_key 正确密钥通过，错误密钥失败
    assert!(verify_key(&enc[..PAGE_SIZE], &salt, &raw_key));
    let bad = deterministic_bytes(32, 200);
    assert!(!verify_key(&enc[..PAGE_SIZE], &salt, &bad));

    // enc_key 快筛路径也应通过
    let (enc_key, _) = derive_keys(&raw_key, &salt);
    assert!(verify_enc_key(&enc[..PAGE_SIZE], &salt, &enc_key));

    // 解密还原：第 1 页头被替成 SQLite 头，其余可用区一致
    let dec = decrypt_db(&enc, &bytes_to_hex(&raw_key), None).unwrap();
    assert_eq!(&dec[..16], &SQLITE_HEADER[..]);
    // 第 1 页可用区还原一致，但偏移 18/19 被版本补丁改成 1（真实库那是 SQLite 头字段）。
    assert_eq!(&dec[16..18], &plain[16..18]);
    assert_eq!(
        &dec[20..PAGE_SIZE - RESERVE],
        &plain[20..PAGE_SIZE - RESERVE]
    );
    for i in 1..3 {
        let a = i * PAGE_SIZE;
        assert_eq!(
            &dec[a..a + PAGE_SIZE - RESERVE],
            &plain[a..a + PAGE_SIZE - RESERVE]
        );
    }
    // 文件头版本已改 1
    assert_eq!(dec[18], 1);
    assert_eq!(dec[19], 1);
}

#[test]
fn wal_parses_committed_frames_only() {
    // 构造一个两帧 WAL：帧1 未提交，帧2 提交（commit_size=2）。
    let salt = [0xABu8; 8];
    let mut wal = Vec::new();
    // header
    wal.extend_from_slice(&WAL_MAGICS[0].to_be_bytes());
    wal.extend_from_slice(&0u32.to_be_bytes()); // version
    wal.extend_from_slice(&(PAGE_SIZE as u32).to_be_bytes());
    wal.extend_from_slice(&0u32.to_be_bytes()); // checkpoint seq
    wal.extend_from_slice(&salt); // salt-1 + salt-2 (8 bytes)
    wal.extend_from_slice(&[0u8; 8]); // checksum
    assert_eq!(wal.len(), WAL_HDR_SZ);
    // frame 1: pgno=5, commit=0
    let frame = |pgno: u32, commit: u32| {
        let mut f = Vec::new();
        f.extend_from_slice(&pgno.to_be_bytes());
        f.extend_from_slice(&commit.to_be_bytes());
        f.extend_from_slice(&salt);
        f.extend_from_slice(&[0u8; 8]);
        f.extend_from_slice(&vec![0u8; PAGE_SIZE]);
        f
    };
    wal.extend_from_slice(&frame(5, 0));
    wal.extend_from_slice(&frame(6, 2));
    let (frames, db_pages) = wal_committed_frames(&wal);
    assert_eq!(db_pages, 2);
    assert!(frames.contains_key(&5));
    assert!(frames.contains_key(&6));
}

#[test]
fn hex_roundtrip() {
    let b = deterministic_bytes(16, 1);
    assert_eq!(hex_to_bytes(&bytes_to_hex(&b)).unwrap(), b);
    assert!(hex_to_bytes("zz").is_none());
    assert!(hex_to_bytes("abc").is_none());
}
