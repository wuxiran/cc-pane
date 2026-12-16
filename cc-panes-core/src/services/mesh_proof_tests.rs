use super::*;

#[test]
fn hmac_matches_rfc4231_case_2() {
    let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
    let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hex,
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

#[test]
fn long_keys_are_hashed_first() {
    // RFC 4231 case 6：131 字节的 0xaa。
    let key = [0xaa_u8; 131];
    let mac = hmac_sha256(
        &key,
        b"Test Using Larger Than Block-Size Key - Hash Key First",
    );
    let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hex,
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
    );
}

#[test]
fn proof_depends_on_token_and_nonce() {
    let nonce = "n".repeat(NONCE_MIN);
    let (id_a, proof_a) = expected_proof("ccp_dev_a", &nonce);
    let (id_b, proof_b) = expected_proof("ccp_dev_b", &nonce);
    assert_ne!(id_a, id_b);
    assert_ne!(proof_a, proof_b);
    assert_eq!(id_a.len(), KEY_ID_LEN);
    assert_ne!(
        proof_a,
        expected_proof("ccp_dev_a", &"m".repeat(NONCE_MIN)).1
    );
    // 对端只有摘要也能算出同一个证明。
    let digest = sha256_hex("ccp_dev_a");
    assert_eq!(mesh_key_id(&digest), id_a);
    assert!(proof_matches(&proof_a, &mesh_proof(&digest, &nonce)));
    assert!(!proof_matches(&proof_a, &proof_b));
}

#[test]
fn nonce_shape_is_bounded() {
    assert!(valid_nonce(&"a".repeat(NONCE_MIN)));
    assert!(!valid_nonce("short"));
    assert!(!valid_nonce(&"a".repeat(NONCE_MAX + 1)));
    assert!(!valid_nonce(&format!("{}{}", "a".repeat(NONCE_MIN), " x")));
}
