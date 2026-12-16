use super::*;
#[test]
fn origin_and_host_are_both_checked() {
    for (host, origin, auth, allowed) in [
        ("localhost:8080", "http://localhost:8080", false, true),
        ("[::1]:8080", "http://[::1]:8080", false, true),
        ("localhost:8080", "https://untrusted.example", false, false),
        ("localhost:8080", "http://localhost:9999", false, false),
        ("localhost:8080", "null", false, false),
        (
            "rebound.example:8080",
            "http://rebound.example:8080",
            false,
            false,
        ),
        ("private.example", "https://private.example", true, true),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        headers.insert(header::ORIGIN, origin.parse().unwrap());
        assert_eq!(trusted(&headers, auth), allowed, "{host} / {origin}");
    }
}
