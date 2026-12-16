use super::is_allowed_local_origin;

#[test]
fn accepts_local_origins() {
    for origin in [
        "http://localhost",
        "https://localhost",
        "http://localhost:14200",
        "https://localhost:443",
        "http://127.0.0.1",
        "http://127.0.0.1:5173",
        "https://127.0.0.1:65535",
        "http://[::1]",
        "http://[::1]:8080",
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ] {
        assert!(is_allowed_local_origin(origin.as_bytes()), "{origin}");
    }
}

#[test]
fn rejects_lookalike_and_malformed_origins() {
    for origin in [
        "http://localhost.evil.com",
        "http://localhost.evil.com:80",
        "http://localhost@evil.com",
        "http://localhost:80@evil.com",
        "http://127.0.0.1.nip.io",
        "http://127.0.0.1@evil.com",
        "http://localhost/",
        "http://localhost/path",
        "http://localhost:",
        "http://localhost:0",
        "http://localhost:65536",
        "http://localhost:123456",
        "http://localhost:80a",
        "http://localhost:+80",
        "http://[::1].evil.com",
        "http://[::1]x",
        "http://[::2]",
        "http://tauri.localhost:1234",
        "http://evil.tauri.localhost",
        "ftp://localhost",
        "tauri://localhost.evil.com",
        "tauri://evil.com",
        "null",
        "",
        "https://evil.com",
    ] {
        assert!(!is_allowed_local_origin(origin.as_bytes()), "{origin}");
    }
}

#[test]
fn rejects_non_utf8() {
    assert!(!is_allowed_local_origin(b"http://localhost\xff"));
}
