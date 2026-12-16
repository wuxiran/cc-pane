use super::*;

fn agent(distribution: Value) -> RegistryAgent {
    serde_json::from_value(serde_json::json!({
        "id": "demo",
        "name": "Demo",
        "version": "1.0.0",
        "distribution": distribution,
    }))
    .unwrap()
}

#[test]
fn package_managers_win_over_binaries() {
    let picked = pick_distribution(&agent(serde_json::json!({
        "binary": {"darwin-aarch64": {"archive": "x", "cmd": "./x"}},
        "uvx": {"package": "demo"},
        "npx": {"package": "demo"},
    })));
    assert_eq!(picked, Some("npx"));
}

#[test]
fn binary_without_this_platform_is_unavailable() {
    let picked = pick_distribution(&agent(serde_json::json!({
        "binary": {"plan9-mips": {"archive": "x", "cmd": "./x"}},
    })));
    assert_eq!(picked, None);
}

#[test]
fn archive_kind_is_sniffed_from_magic_bytes() {
    assert_eq!(archive_kind(&[0x1f, 0x8b, 0]), "tar.gz");
    assert_eq!(archive_kind(b"BZh91AY"), "tar.bz2");
    assert_eq!(archive_kind(b"PK\x03\x04rest"), "zip");
    assert_eq!(archive_kind(b"\xcf\xfa\xed\xfe"), "raw");
}

#[test]
fn checksum_mismatch_is_rejected_and_missing_checksum_is_allowed() {
    let digest = hex_lower(&Sha256::digest(b"hello"));
    assert!(verify_sha256(b"hello", Some(&digest)).is_ok());
    assert!(verify_sha256(b"hello", Some(&digest.to_uppercase())).is_ok());
    assert!(verify_sha256(b"hello", None).is_ok());
    assert!(verify_sha256(b"tampered", Some(&digest)).is_err());
}
