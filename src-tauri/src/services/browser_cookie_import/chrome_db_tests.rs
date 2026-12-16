use super::super::crypto::{derive_key, encrypt_for_test};
use super::*;

const NOW: i64 = 1_800_000_000;

fn chrome_time(unix: i64) -> i64 {
    (unix + CHROME_EPOCH_OFFSET_SECS) * 1_000_000
}

fn row(host: &str) -> RawCookieRow {
    RawCookieRow {
        host_key: host.into(),
        name: "sid".into(),
        value: "plain".into(),
        path: "/".into(),
        expires_utc: chrome_time(NOW + 3600),
        has_expires: true,
        samesite: -1,
        ..Default::default()
    }
}

#[test]
fn browser_epoch_conversion() {
    assert_eq!(chrome_time_to_unix(0, true), None);
    assert_eq!(chrome_time_to_unix(chrome_time(NOW), false), None);
    assert_eq!(chrome_time_to_unix(chrome_time(NOW), true), Some(NOW));
    // 1970-01-01 本身
    assert_eq!(chrome_time_to_unix(11_644_473_600_000_000, true), Some(0));
}

#[test]
fn browser_samesite_mapping() {
    assert_eq!(map_samesite(-1), None);
    assert_eq!(map_samesite(0), Some(SameSite::None));
    assert_eq!(map_samesite(1), Some(SameSite::Lax));
    assert_eq!(map_samesite(2), Some(SameSite::Strict));
}

#[test]
fn browser_skips_expired_and_partitioned() {
    let mut expired = row("example.com");
    expired.expires_utc = chrome_time(NOW - 1);
    assert_eq!(
        row_to_cookie(&expired, None, 24, NOW).unwrap_err(),
        RowOutcome::Skipped
    );
    let mut partitioned = row("example.com");
    partitioned.top_frame_site_key = "https://top.example".into();
    assert_eq!(
        row_to_cookie(&partitioned, None, 24, NOW).unwrap_err(),
        RowOutcome::Skipped
    );
}

#[test]
fn browser_session_cookie_has_no_expiry() {
    let mut session = row("example.com");
    session.expires_utc = 0;
    let c = row_to_cookie(&session, None, 24, NOW).unwrap();
    assert!(c.expires().is_none());
}

#[test]
fn browser_domain_cookie_keeps_leading_dot_through_cookie_crate() {
    let c = row_to_cookie(&row(".example.com"), None, 24, NOW).unwrap();
    assert_eq!(c.domain(), Some(".example.com"));
    let host_only = row_to_cookie(&row("www.example.com"), None, 24, NOW).unwrap();
    assert_eq!(host_only.domain(), Some("www.example.com"));
}

#[test]
fn browser_maps_flags_and_expiry() {
    let mut r = row(".example.com");
    r.is_secure = true;
    r.is_httponly = true;
    r.samesite = 1;
    r.path = String::new();
    let c = row_to_cookie(&r, None, 24, NOW).unwrap();
    assert_eq!(c.secure(), Some(true));
    assert_eq!(c.http_only(), Some(true));
    assert_eq!(c.same_site(), Some(SameSite::Lax));
    assert_eq!(c.path(), Some("/"));
    assert_eq!(
        c.expires_datetime().map(|d| d.unix_timestamp()),
        Some(NOW + 3600)
    );
}

#[test]
fn browser_decrypts_encrypted_rows() {
    let key = derive_key(b"pw");
    let mut r = row(".example.com");
    r.value.clear();
    r.encrypted_value = encrypt_for_test(&key, ".example.com", "secret", 24);
    let c = row_to_cookie(&r, Some(&key), 24, NOW).unwrap();
    assert_eq!(c.value(), "secret");
    // 没有 key / key 错 → Failed
    assert_eq!(
        row_to_cookie(&r, None, 24, NOW).unwrap_err(),
        RowOutcome::Failed
    );
    let wrong = derive_key(b"nope");
    assert_eq!(
        row_to_cookie(&r, Some(&wrong), 24, NOW).unwrap_err(),
        RowOutcome::Failed
    );
}

#[test]
fn browser_rejects_shapes_nshttpcookie_would_refuse() {
    let mut r = row("example.com");
    r.value = "a;b".into();
    assert_eq!(
        row_to_cookie(&r, None, 24, NOW).unwrap_err(),
        RowOutcome::Skipped
    );
    let mut r = row("example.com");
    r.name.clear();
    assert_eq!(
        row_to_cookie(&r, None, 24, NOW).unwrap_err(),
        RowOutcome::Skipped
    );
    assert_eq!(
        row_to_cookie(&row("."), None, 24, NOW).unwrap_err(),
        RowOutcome::Skipped
    );
}

#[test]
fn browser_reads_rows_from_sqlite() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);
             INSERT INTO meta VALUES('version','24');
             CREATE TABLE cookies(host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB,
               path TEXT, expires_utc INTEGER, has_expires INTEGER, is_secure INTEGER,
               is_httponly INTEGER, samesite INTEGER, top_frame_site_key TEXT);
             INSERT INTO cookies VALUES('.a.com','n','v',X'','/',0,0,1,0,2,'');",
    )
    .unwrap();
    assert_eq!(schema_version(&conn).unwrap(), 24);
    let rows = read_rows(&conn).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].samesite, 2);
    assert!(rows[0].is_secure);
}
