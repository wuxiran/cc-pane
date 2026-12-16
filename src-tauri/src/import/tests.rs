use super::*;

#[test]
fn parses_provider() {
    let u = "ccpanes://v1/import?resource=provider&name=Test&app=claude&endpoint=https://a.com,https://b.com&apiKey=sk-x";
    let r = parse_import_url(u).unwrap();
    match r {
        ImportRequest::Provider(p) => {
            assert_eq!(p.name, "Test");
            assert_eq!(p.app, "claude");
            assert_eq!(p.endpoints, vec!["https://a.com", "https://b.com"]);
            assert_eq!(p.api_key.as_deref(), Some("sk-x"));
        }
        _ => panic!("wrong variant"),
    }
}

#[test]
fn parses_skill_by_id() {
    let r = parse_import_url("ccpanes://v1/import?resource=skill&id=rust-patterns").unwrap();
    assert_eq!(
        r,
        ImportRequest::Skill(SkillImport {
            id: Some("rust-patterns".into()),
            repo: None
        })
    );
}

#[test]
fn parses_mcp_base64_config() {
    let cfg =
        base64::engine::general_purpose::STANDARD.encode(br#"{"command":"npx","args":["-y","x"]}"#);
    let u = format!("ccpanes://v1/import?resource=mcp&name=srv&config={cfg}");
    match parse_import_url(&u).unwrap() {
        ImportRequest::Mcp(m) => {
            assert_eq!(m.name, "srv");
            assert_eq!(m.config.get("command").unwrap(), "npx");
        }
        _ => panic!("wrong variant"),
    }
}

#[test]
fn rejects_bad_scheme_and_version() {
    assert!(parse_import_url("https://v1/import?resource=provider").is_err());
    assert!(parse_import_url("ccpanes://v2/import?resource=provider&name=a&app=claude").is_err());
    assert!(parse_import_url("ccpanes://v1/import?resource=skill").is_err());
    assert!(parse_import_url("ccpanes://v1/other?resource=skill&id=a").is_err());
}

#[test]
fn dev_scheme_accepted() {
    assert!(is_import_url("ccpanes-dev://v1/import?resource=skill&id=x"));
    assert!(parse_import_url("ccpanes-dev://v1/import?resource=skill&id=x").is_ok());
}

#[test]
fn parses_session_link() {
    let r =
        parse_import_url("ccpanes://v1/session?cli=claude&id=abc-1_2&project=%2Fwork%2Fmy%20app")
            .unwrap();
    assert_eq!(
        r,
        ImportRequest::Session(SessionLink {
            cli: "claude".into(),
            id: "abc-1_2".into(),
            project: "/work/my app".into(),
        })
    );
}

#[test]
fn rejects_unsafe_session_links() {
    for url in [
        "ccpanes://v1/session?cli=bash&id=a&project=/w",
        "ccpanes://v1/session?cli=claude&id=a;rm&project=/w",
        "ccpanes://v1/session?cli=claude&id=../a&project=/w",
        "ccpanes://v1/session?cli=claude&project=/w",
        "ccpanes://v1/session?cli=claude&id=a",
    ] {
        assert!(parse_import_url(url).is_err(), "{url}");
    }
}
