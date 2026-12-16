use super::chrome_db::RawCookieRow;
use super::*;

#[test]
fn browser_decode_rows_counts_outcomes_and_domains() {
    let base = RawCookieRow {
        host_key: ".a.com".into(),
        name: "n".into(),
        value: "v".into(),
        path: "/".into(),
        samesite: -1,
        ..Default::default()
    };
    let mut partitioned = base.clone();
    partitioned.top_frame_site_key = "https://x.com".into();
    let mut encrypted = base.clone();
    encrypted.encrypted_value = b"v10garbage".to_vec();
    let mut other = base.clone();
    other.host_key = "www.b.com".into();
    let mut same_site_as_a = base.clone();
    same_site_as_a.host_key = "a.com".into();
    let decoded = decode_rows(
        &[base, partitioned, encrypted, other, same_site_as_a],
        None,
        24,
        0,
    );
    assert_eq!(decoded.cookies.len(), 3);
    assert_eq!(decoded.skipped, 1);
    assert_eq!(decoded.failed, 1);
    assert_eq!(count_domains(&decoded.cookies), 2);
}

#[test]
fn browser_temp_copy_is_removed_on_drop() {
    let src_dir = std::env::temp_dir().join(format!("ccpanes-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = src_dir.join("Cookies");
    std::fs::write(&src, b"db").unwrap();
    std::fs::write(src_dir.join("Cookies-wal"), b"wal").unwrap();
    let copy = TempCopy::of_sqlite(&src).unwrap();
    let dir = copy.dir.clone();
    assert!(dir.join("Cookies-wal").is_file());
    drop(copy);
    assert!(!dir.exists());
    std::fs::remove_dir_all(src_dir).unwrap();
}
