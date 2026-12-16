use super::*;

#[test]
fn path_allowlist_matches_contract_only() {
    for ok in [
        "engines",
        "history",
        "chats",
        "chats/mobile-1",
        "chats/tab_1/prompt",
        "chats/x/config",
        "chats/x/elicitation",
    ] {
        assert!(is_allowed_path(ok), "{ok}");
    }
    for bad in [
        "",
        "chats/../mcp",
        "chats/a/b/c",
        "chats/a/unknown",
        "ws/a",
        "chats/%2e%2e",
        "chats//prompt",
    ] {
        assert!(!is_allowed_path(bad), "{bad}");
    }
}

#[test]
fn after_seq_query_parsing() {
    assert_eq!(after_seq(Some("afterSeq=42")), 42);
    assert_eq!(after_seq(Some("token=x&afterSeq=7")), 7);
    assert_eq!(after_seq(Some("afterSeq=nope")), 0);
    assert_eq!(after_seq(None), 0);
}

#[test]
fn origin_header_is_url_encoded() {
    assert_eq!(
        origin_header_value("device:mac").to_str().unwrap(),
        "device%3Amac"
    );
    let encoded = origin_header_value("device:吴的 iPhone");
    assert_eq!(
        urlencoding::decode(encoded.to_str().unwrap()).unwrap(),
        "device:吴的 iPhone"
    );
}
